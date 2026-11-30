// @ts-expect-error node:fs is untyped in the frontend tsconfig
import { readFileSync } from 'node:fs';
import '../../i18n';
import { afterEach, beforeEach, describe, expect, it, onTestFinished, vi } from 'vitest';
import { act, fireEvent, render, renderHook, screen, within } from '@testing-library/react';
import StudioDevelop from './StudioDevelop';
import { useKeyboardShortcuts } from '../../hooks/useKeyboardShortcuts';
import { useEditorStore } from '../../store/useEditorStore';
import { useUIStore } from '../../store/useUIStore';
import { useProcessStore } from '../../store/useProcessStore';
import { debouncedSetHistory } from '../../hooks/useEditorActions';
import { INITIAL_ADJUSTMENTS } from '../../utils/adjustments';
import { Panel, type AppSettings, type SelectedImage } from '../ui/AppProperties';
import { Mask, SubMaskMode } from '../panel/right/Masks';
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

describe('layers on top of the Adjustments tab (Capture One)', () => {
  it('selecting a layer keeps the tab and the tools then edit the layer', () => {
    const adjustments = structuredClone(INITIAL_ADJUSTMENTS);
    adjustments.masks = [{ ...structuredClone(INITIAL_MASK_CONTAINER), id: 'sky', name: 'Sky', subMasks: [] }];
    useEditorStore.setState({ adjustments });
    mount();
    expect(screen.getByRole('button', { name: 'Adjustments' }).getAttribute('aria-pressed')).toBe('true');
    fireEvent.click(screen.getByRole('button', { name: 'Select Sky' }));
    expect(useUIStore.getState().activePanel).toBe(Panel.Masks);
    expect(screen.getByRole('button', { name: 'Adjustments' }).getAttribute('aria-pressed')).toBe('true');
    openGroups();
    edit('Exposure', 0.7);
    const state = useEditorStore.getState().adjustments;
    expect(state.masks[0].adjustments.exposure).toBe(0.7);
    expect(state.exposure).toBe(INITIAL_ADJUSTMENTS.exposure);
    // Effects belong to the photograph only.
    expect(screen.queryByText('Effects')).toBeNull();
  });
});

describe('layer order (Photoshop)', () => {
  const withLayers = () => {
    const adjustments = structuredClone(INITIAL_ADJUSTMENTS);
    adjustments.masks = ['a', 'b', 'c'].map((id) => ({
      ...structuredClone(INITIAL_MASK_CONTAINER),
      id,
      name: `Layer ${id}`,
      subMasks: []
    }));
    useEditorStore.setState({ adjustments });
    useUIStore.setState({ activePanel: Panel.Masks });
    render(
      <ContextMenuProvider>
        <StudioDevelop />
      </ContextMenuProvider>
    );
  };
  const order = () => useEditorStore.getState().adjustments.masks.map((m) => m.id);
  const rows = () => [...document.querySelectorAll<HTMLElement>('[data-layer-row]')].map((row) => row.dataset.layerRow);

  it('lists the last applied layer on top and Background at the bottom', () => {
    withLayers();
    expect(rows()).toEqual(['c', 'b', 'a', 'background']);
  });

  it('moves a layer from its context menu', () => {
    withLayers();
    fireEvent.contextMenu(screen.getByRole('button', { name: 'Select Layer a' }));
    fireEvent.click(screen.getByText('Move Layer Up'));
    expect(order()).toEqual(['b', 'a', 'c']);
    expect(rows()).toEqual(['c', 'a', 'b', 'background']);
  });

  it('drags a layer onto Background to apply it first, without selecting it', () => {
    withLayers();
    const background = document.querySelector<HTMLElement>('[data-layer-row="background"]')!;
    document.elementFromPoint = vi.fn(() => background);
    const select = screen.getByRole('button', { name: 'Select Layer c' });
    fireEvent.pointerDown(select, { clientX: 10, clientY: 10 });
    act(() => {
      document.dispatchEvent(new MouseEvent('pointermove', { clientX: 10, clientY: 60 }));
    });
    expect(document.querySelector('.studio-drag-ghost')?.textContent).toBe('Layer c');
    act(() => {
      document.dispatchEvent(new MouseEvent('pointerup', { clientX: 10, clientY: 60 }));
    });
    fireEvent.click(select);
    expect(order()).toEqual(['c', 'a', 'b']);
    expect(useEditorStore.getState().activeMaskContainerId).not.toBe('c');
    expect(document.querySelector('.studio-drag-ghost')).toBeNull();
  });
});

describe("selections, ranges and components (Lightroom's mask menu)", () => {
  const withMenu = () => {
    render(
      <ContextMenuProvider>
        <StudioDevelop />
      </ContextMenuProvider>
    );
    openLayersTab();
  };
  const last = () => useEditorStore.getState().adjustments.masks.at(-1)!;
  beforeEach(() => useUIStore.setState({ activePanel: Panel.Masks }));
  /** A new layer: from the grid while there are none, then from the "+". */
  const newLayer = (tile: string, menuItem: string) => {
    const button = screen.queryByRole('button', { name: tile });
    if (button) return fireEvent.click(button);
    fireEvent.click(screen.getByRole('button', { name: 'New layer' }));
    fireEvent.click(screen.getAllByRole('menuitem', { name: menuItem }).at(-1)!);
  };

  it('creates automatic selections and ranges as new layers', () => {
    withMenu();
    const kinds: [string, string, string, boolean][] = [
      ['subject', 'Subject', Mask.AiForeground, false],
      ['sky', 'Sky', Mask.AiSky, false],
      ['background', 'Background', Mask.AiForeground, true],
      ['object', 'Object', Mask.AiSubject, false],
      ['color range', 'Color range', Mask.Color, false],
      ['depth range', 'Depth range', Mask.AiDepth, false]
    ];
    for (const [label, item, type, invert] of kinds) {
      newLayer(`New ${label} layer`, item);
      expect(last().subMasks[0]).toMatchObject({ type, invert });
      expect(useEditorStore.getState().activeMaskId).toBe(last().subMasks[0].id);
    }
    // The automatic ones start without data, which the editor then computes.
    expect(last().subMasks[0].parameters.maskDataBase64).toBeNull();
    // A luminance range is the whole photo limited to a luma range.
    newLayer('New luminance range layer', 'Luminance range');
    expect(last().subMasks.map((m) => m.type)).toEqual([Mask.All, Mask.LumaRange]);
  });

  it("makes a People layer of one person's parts", async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    const person = (index: number, hasFeatures: boolean) => ({
      index,
      face: [0.1 + index * 0.5, 0.1, 0.1, 0.1],
      thumbnail: 'data:image/jpeg;base64,',
      hasFeatures
    });
    vi.mocked(invoke).mockImplementation(
      (name: string) =>
        Promise.resolve(
          name === 'detect_people' ? [person(0, true), person(1, false)] : name === 'load_metadata' ? {} : undefined
        ) as never
    );
    withMenu();
    fireEvent.click(screen.getByRole('button', { name: 'New people layer' }));
    expect(last().subMasks[0]).toMatchObject({
      type: Mask.AiPeople,
      parameters: { parts: ['entirePerson'], person: null, maskDataBase64: null }
    });
    await act(async () => {
      await vi.runAllTimersAsync();
    });
    expect(vi.mocked(invoke).mock.calls.some(([name]) => name === 'detect_people')).toBe(true);
    fireEvent.click(screen.getByRole('radio', { name: 'Person 2' }));
    expect(last().subMasks[0].parameters).toMatchObject({ person: 1, maskDataBase64: null });
    // A face seen in profile has no lips to select.
    expect((screen.getByRole('checkbox', { name: 'Lips' }) as HTMLInputElement).disabled).toBe(true);
    fireEvent.click(screen.getByRole('checkbox', { name: 'Face skin' }));
    expect(last().subMasks[0].parameters.parts).toEqual(['faceSkin']);
    vi.mocked(invoke).mockImplementation(
      (name: string) => Promise.resolve(name === 'load_metadata' ? {} : undefined) as never
    );
  });

  it('adds, subtracts and intersects components and changes their mode', () => {
    withMenu();
    fireEvent.click(screen.getByRole('button', { name: 'New sky layer' }));
    fireEvent.click(screen.getByRole('button', { name: 'Subtract' }));
    fireEvent.click(screen.getAllByRole('menuitem', { name: 'Object' }).at(-1)!);
    expect(last().subMasks.map((m) => [m.type, m.mode])).toEqual([
      [Mask.AiSky, SubMaskMode.Additive],
      [Mask.AiSubject, SubMaskMode.Subtractive]
    ]);
    expect(screen.getByRole('note').textContent).toMatch(/box/);
    // The mode glyph opens Add / Subtract / Intersect; the first component has none.
    expect(screen.queryByRole('button', { name: /^Mode of Sky/ })).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Mode of Object: Subtract' }));
    fireEvent.click(screen.getAllByRole('menuitemradio', { name: 'Intersect' }).at(-1)!);
    expect(last().subMasks[1].mode).toBe(SubMaskMode.Intersect);
    expect(screen.getByRole('button', { name: 'Mode of Object: Intersect' })).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: 'Invert Object' }));
    expect(last().subMasks[1].invert).toBe(true);
    fireEvent.click(screen.getByRole('button', { name: 'Delete Object' }));
    expect(last().subMasks).toHaveLength(1);
  });

  it('marks the component picked in the list (or just added) for Delete, not a selected layer', () => {
    withMenu();
    fireEvent.click(screen.getByRole('button', { name: 'New sky layer' }));
    expect(useEditorStore.getState().focusedMaskComponentId).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Subtract' }));
    fireEvent.click(screen.getAllByRole('menuitem', { name: 'Object' }).at(-1)!);
    const [sky, object] = last().subMasks;
    expect(useEditorStore.getState().focusedMaskComponentId).toBe(object.id);
    fireEvent.click(screen.getByRole('button', { name: 'Select Sky' }));
    expect(useEditorStore.getState()).toMatchObject({ activeMaskId: sky.id, focusedMaskComponentId: sky.id });
    fireEvent.click(screen.getByRole('button', { name: `Select ${last().name}` }));
    expect(useEditorStore.getState().focusedMaskComponentId).toBeNull();
  });

  it("sets a depth range's limits and a colour range's refinement", () => {
    withMenu();
    fireEvent.click(screen.getByRole('button', { name: 'New depth range layer' }));
    for (const [name, value] of [
      ['Far limit value (%)', '30'],
      ['Near limit value (%)', '80']
    ]) {
      const input = screen.getByRole('textbox', { name });
      fireEvent.focus(input);
      fireEvent.change(input, { target: { value } });
      fireEvent.blur(input);
    }
    expect(last().subMasks[0].parameters).toMatchObject({ minDepth: 30, maxDepth: 80 });
    newLayer('New color range layer', 'Color range');
    edit('Color range refine', 45);
    expect(last().subMasks[0].parameters).toMatchObject({ refine: 45 });
    expect(last().subMasks[0].parameters.tolerance).toBeUndefined();
  });

  it('renames, duplicates and duplicates inverted from the layer menu', () => {
    withMenu();
    fireEvent.click(screen.getByRole('button', { name: 'New sky layer' }));
    const sky = last();
    fireEvent.contextMenu(screen.getByRole('button', { name: `Select ${sky.name}` }));
    fireEvent.click(screen.getAllByRole('menuitem', { name: /Duplicate and Invert/ }).at(-1)!);
    const copy = last();
    expect(copy.id).not.toBe(sky.id);
    expect(copy.invert).toBe(!sky.invert);
    expect(copy.subMasks[0].id).not.toBe(sky.subMasks[0].id);
    fireEvent.contextMenu(screen.getByRole('button', { name: `Select ${copy.name}` }));
    fireEvent.click(screen.getAllByRole('menuitem', { name: /Rename Layer/ }).at(-1)!);
    const input = screen.getByRole('textbox', { name: `Name of ${copy.name}` });
    fireEvent.change(input, { target: { value: 'Foreground' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(last().name).toBe('Foreground');
  });
});

describe("layer panel (Capture One's list, Lightroom's components)", () => {
  const withMenu = () => {
    render(
      <ContextMenuProvider>
        <StudioDevelop />
      </ContextMenuProvider>
    );
    openLayersTab();
  };
  const image = { width: 6000, height: 4000 } as SelectedImage;
  beforeEach(() => useUIStore.setState({ activePanel: Panel.Masks }));
  afterEach(() => useProcessStore.setState({ activeAiTasks: {} }));

  it('offers every kind as a grid of tiles while the photo has no layers', () => {
    withMenu();
    const grid = screen.getByRole('group', { name: 'New layer' });
    const groups = within(grid).getAllByRole('group');
    expect(groups.map((g) => g.querySelector('p')?.textContent)).toEqual(['Draw', 'Select', 'Range']);
    expect(groups.map((g) => within(g).getAllByRole('button').length)).toEqual([3, 6, 3]);
    // Each tile shows an icon above a short name.
    expect(within(groups[2]).getByRole('button', { name: 'New depth range layer' }).textContent).toBe('Depth');
    expect(
      within(grid)
        .getAllByRole('button')
        .every((b) => b.querySelector('svg'))
    ).toBe(true);
    // No list yet: not even Background.
    expect(document.querySelector('[data-layer-row]')).toBeNull();
    fireEvent.click(within(groups[0]).getByRole('button', { name: 'New brush layer' }));
    const layer = useEditorStore.getState().adjustments.masks[0];
    expect(layer.subMasks[0].type).toBe(Mask.Brush);
    // Once a layer exists the list replaces the grid.
    expect(screen.queryByRole('group', { name: 'New layer' })).toBeNull();
    expect([...document.querySelectorAll<HTMLElement>('[data-layer-row]')].map((r) => r.dataset.layerRow)).toEqual([
      layer.id,
      'background'
    ]);
  });

  it('adds a layer of any kind from the grouped + menu', () => {
    withMenu();
    fireEvent.click(screen.getByRole('button', { name: 'New sky layer' }));
    fireEvent.click(screen.getByRole('button', { name: 'New layer' }));
    const menu = screen.getAllByRole('menu').at(-1)!;
    expect([...menu.querySelectorAll('.rawtonic-menu-group')].map((h) => h.textContent)).toEqual([
      'Draw',
      'Select',
      'Range'
    ]);
    const items = within(menu).getAllByRole('menuitem');
    expect(items.map((i) => i.textContent)).toEqual([
      'Brush',
      'Linear',
      'Radial',
      'Subject',
      'Sky',
      'Background',
      'Object',
      'People',
      'Landscape',
      'Color range',
      'Luminance range',
      'Depth range'
    ]);
    // Menus are text-first (VISCALM1): no per-item icons.
    expect(items.some((i) => i.querySelector('svg'))).toBe(false);
    fireEvent.click(within(menu).getByRole('menuitem', { name: 'Radial' }));
    const masks = useEditorStore.getState().adjustments.masks;
    expect(masks.map((m) => m.subMasks[0].type)).toEqual([Mask.AiSky, Mask.Radial]);
    expect(useEditorStore.getState().activeMaskContainerId).toBe(masks[1].id);
  });

  it('keeps every layer kind one click away in the quick row once layers exist, as the + menu does', () => {
    withMenu();
    fireEvent.click(screen.getByRole('button', { name: 'New sky layer' }));
    const quick = screen.getByRole('toolbar', { name: 'Quick new layer' });
    const buttons = within(quick).getAllByRole('button');
    // The new-layer grid's kinds in its groups and order.
    expect(buttons.map((b) => b.getAttribute('aria-label'))).toEqual([
      'New brush layer',
      'New linear gradient layer',
      'New radial gradient layer',
      'New subject layer',
      'New sky layer',
      'New background layer',
      'New object layer',
      'New people layer',
      'New landscape layer',
      'New color range layer',
      'New luminance range layer',
      'New depth range layer'
    ]);
    expect(buttons.every((b) => b.querySelector('svg') && b.title)).toBe(true);
    // Without its id, a component is the same whichever way it was made.
    const shape = (index: number) =>
      useEditorStore.getState().adjustments.masks[index].subMasks.map(({ id: _, ...rest }) => rest);
    const menuItems = [
      'Brush',
      'Linear',
      'Radial',
      'Subject',
      'Sky',
      'Background',
      'Object',
      'People',
      'Landscape',
      'Color range',
      'Luminance range',
      'Depth range'
    ];
    menuItems.forEach((item, i) => {
      const before = useEditorStore.getState().adjustments.masks.length;
      // Plain DOM lookups: a role query over the whole Develop tree costs ~0.1 s each, 24 times here.
      fireEvent.click(document.querySelectorAll('[role="toolbar"][aria-label="Quick new layer"] button')[i]);
      const masks = useEditorStore.getState().adjustments.masks;
      expect(masks).toHaveLength(before + 1);
      expect(useEditorStore.getState().activeMaskContainerId).toBe(masks.at(-1)!.id);
      fireEvent.click(screen.getByRole('button', { name: 'New layer' }));
      fireEvent.click(
        within([...document.querySelectorAll<HTMLElement>('[role="menu"]')].at(-1)!).getByRole('menuitem', {
          name: item
        })
      );
      expect(shape(before)).toEqual(shape(before + 1));
    });
    // 24 layers made and checked: 3.1 s alone (FTT1 2026-11-29); it timed out at 20 s in a one-worker ship run at
    // host load ≈ 17, so the limit is 60 s as headroom.
  }, 60_000);

  it('disables the quick row, as the + menu, until the photo is ready', () => {
    withMenu();
    fireEvent.click(screen.getByRole('button', { name: 'New sky layer' }));
    act(() =>
      useEditorStore.setState({
        selectedImage: { ...useEditorStore.getState().selectedImage!, isReady: false }
      })
    );
    const quick = screen.getByRole('toolbar', { name: 'Quick new layer' });
    expect(
      within(quick)
        .getAllByRole('button')
        .every((b) => (b as HTMLButtonElement).disabled)
    ).toBe(true);
    expect((screen.getByRole('button', { name: 'New layer' }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(within(quick).getByRole('button', { name: 'New subject layer' }));
    expect(useEditorStore.getState().adjustments.masks).toHaveLength(1);
  });

  it("keeps the selected layer's sliders outside the layer list, which scrolls on its own, with 25 layers", () => {
    const adjustments = structuredClone(INITIAL_ADJUSTMENTS);
    adjustments.masks = Array.from({ length: 25 }, (_, i) => ({
      ...structuredClone(INITIAL_MASK_CONTAINER),
      id: `l${i}`,
      name: `Layer ${i + 1}`,
      subMasks: [createSubMask(Mask.Brush, image)]
    }));
    useEditorStore.setState({ adjustments, activeMaskContainerId: 'l24', activeMaskId: null });
    const scrolled = vi.fn();
    const original = Element.prototype.scrollIntoView;
    Element.prototype.scrollIntoView = scrolled;
    onTestFinished(() => {
      Element.prototype.scrollIntoView = original;
    });
    withMenu();
    const list = screen.getByRole('list', { name: 'Layers' });
    expect(list.querySelector('[data-layer-row="l0"]')).toBeTruthy();
    expect(list.querySelector('[data-layer-row="l24"]')).toBeTruthy();
    // The sliders of the selected layer are not rows of the list, so the
    // list can scroll without taking them away.
    for (const name of ['Opacity', 'Exposure']) {
      const slider = screen.getByRole('slider', { name });
      expect(list.contains(slider)).toBe(false);
    }
    // The selected row is brought into view inside the list, and the list
    // is a bounded area with its own scroll (studio.css).
    expect(scrolled).toHaveBeenCalled();
    const css = readFileSync('src/components/studio/studio.css', 'utf8') as string;
    const rule = /\.studio-layer-list\s*\{[^}]*\}/.exec(css)?.[0] ?? '';
    expect(rule).toMatch(/max-height:\s*min\(\d+px,\s*\d+vh\)/);
    expect(rule).toMatch(/overflow-y:\s*auto/);
  });

  it("nests the selected layer's components under its row, marking busy ones", () => {
    const sky = createSubMask(Mask.AiSky, image);
    const subject = { ...createSubMask(Mask.AiForeground, image), mode: SubMaskMode.Subtractive };
    const brush = createSubMask(Mask.Brush, image);
    const adjustments = structuredClone(INITIAL_ADJUSTMENTS);
    adjustments.masks = [
      { ...structuredClone(INITIAL_MASK_CONTAINER), id: 'a', name: 'Layer 1', subMasks: [brush] },
      { ...structuredClone(INITIAL_MASK_CONTAINER), id: 'b', name: 'Layer 2', subMasks: [sky, subject] }
    ];
    useEditorStore.setState({ adjustments, activeMaskContainerId: 'b', activeMaskId: sky.id });
    useProcessStore.setState({
      activeAiTasks: { [subject.id]: { id: subject.id, type: 'subject', count: 1 } as never }
    });
    withMenu();
    const list = screen.getByRole('list', { name: 'Layers' });
    const components = within(list).getByRole('group', { name: 'Mask components' });
    const rowB = list.querySelector('[data-layer-row="b"]')!;
    const rowA = list.querySelector('[data-layer-row="a"]')!;
    // Directly under the selected (top) layer, before the next layer.
    expect(rowB.nextElementSibling).toBe(components);
    expect(components.nextElementSibling).toBe(rowA);
    expect(
      within(components)
        .getAllByRole('listitem')
        .map((r) => r.textContent)
    ).toEqual(['Sky', 'Subject· computing…']);
    expect(screen.getByRole('button', { name: 'Mode of Subject: Subtract' })).toBeTruthy();
    // Add / Subtract / Intersect sit on one line under the components.
    const combine = within(components).getByRole('group', { name: 'Combine with the mask' });
    expect(
      within(combine)
        .getAllByRole('button')
        .map((b) => b.textContent)
    ).toEqual(['Add', 'Subtract', 'Intersect']);
    // The settings follow below the list: the component's, then the layer's.
    expect(within(list).queryByRole('slider', { name: 'Grow' })).toBeNull();
    expect(screen.getByRole('slider', { name: 'Grow' })).toBeTruthy();
    expect(screen.getByRole('slider', { name: 'Opacity' })).toBeTruthy();
    // Selecting the other layer moves the components under it.
    fireEvent.click(screen.getByRole('button', { name: 'Select Layer 1' }));
    const moved = rowA.nextElementSibling as HTMLElement;
    expect(moved.getAttribute('aria-label')).toBe('Mask components');
    expect(within(moved).getAllByRole('listitem')).toHaveLength(1);
  });

  it('renames a layer by double-clicking its name and deletes it from its menu', () => {
    const adjustments = structuredClone(INITIAL_ADJUSTMENTS);
    adjustments.masks = [{ ...structuredClone(INITIAL_MASK_CONTAINER), id: 'a', name: 'Layer 1', subMasks: [] }];
    useEditorStore.setState({ adjustments });
    withMenu();
    fireEvent.doubleClick(screen.getByRole('button', { name: 'Select Layer 1' }));
    const input = screen.getByRole('textbox', { name: 'Name of Layer 1' });
    fireEvent.change(input, { target: { value: 'Sky warm' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(useEditorStore.getState().adjustments.masks[0].name).toBe('Sky warm');
    fireEvent.contextMenu(screen.getByRole('button', { name: 'Select Sky warm' }));
    fireEvent.click(screen.getAllByRole('menuitem', { name: 'Delete Sky warm' }).at(-1)!);
    expect(useEditorStore.getState().adjustments.masks).toHaveLength(0);
    expect(screen.getByRole('group', { name: 'New layer' })).toBeTruthy();
  });
});

describe('layer rename', () => {
  const startRename = () => {
    const adjustments = structuredClone(INITIAL_ADJUSTMENTS);
    adjustments.masks = [{ ...structuredClone(INITIAL_MASK_CONTAINER), id: 'a', name: 'Layer 1', subMasks: [] }];
    useEditorStore.setState({
      adjustments,
      history: [adjustments],
      historyIndex: 0,
      historyPending: false,
      activeMaskContainerId: 'a',
      activeMaskId: null
    });
    useUIStore.setState({ activeView: 'editor', activePanel: Panel.Masks });
    render(
      <ContextMenuProvider>
        <StudioDevelop />
      </ContextMenuProvider>
    );
    openLayersTab();
    fireEvent.doubleClick(screen.getByRole('button', { name: 'Select Layer 1' }));
    const input = screen.getByRole('textbox', { name: 'Name of Layer 1' }) as HTMLInputElement;
    expect(document.activeElement).toBe(input);
    return input;
  };
  const name = () => useEditorStore.getState().adjustments.masks[0].name;
  const finish = (input: HTMLInputElement, via: 'Enter' | 'blur') => {
    if (via === 'Enter') fireEvent.keyDown(input, { key: 'Enter', code: 'Enter' });
    else fireEvent.blur(input);
  };

  it.each(['Enter', 'blur'] as const)('keeps the new name and closes on %s, as one undo step', (via) => {
    const input = startRename();
    for (const value of ['S', 'Sky', '  Sky warm  ']) {
      fireEvent.change(input, { target: { value } });
      act(() => vi.advanceTimersByTime(1000));
      expect(name()).toBe('Layer 1');
      expect(useEditorStore.getState().history).toHaveLength(1);
    }
    finish(input, via);
    expect(name()).toBe('Sky warm');
    expect(screen.queryByRole('textbox', { name: /^Name of / })).toBeNull();
    expect(screen.getByRole('button', { name: 'Select Sky warm' })).toBeTruthy();
    act(() => debouncedSetHistory.flush());
    expect(useEditorStore.getState().history).toHaveLength(2);
    act(() => useEditorStore.getState().undo());
    expect(name()).toBe('Layer 1');
    act(() => useEditorStore.getState().redo());
    expect(name()).toBe('Sky warm');
  });

  it('discards the draft and closes on Escape without an undo step', () => {
    const input = startRename();
    fireEvent.change(input, { target: { value: 'Discard this name' } });
    fireEvent.keyDown(input, { key: 'Escape', code: 'Escape' });
    act(() => debouncedSetHistory.flush());
    expect(name()).toBe('Layer 1');
    expect(screen.queryByRole('textbox', { name: /^Name of / })).toBeNull();
    expect(screen.getByRole('button', { name: 'Select Layer 1' })).toBeTruthy();
    expect(useEditorStore.getState().history).toHaveLength(1);
  });

  it.each([
    ['Enter', ''],
    ['Enter', '   \t  '],
    ['blur', ''],
    ['blur', '   \t  ']
  ] as const)('keeps the old name for %s with a blank draft (%j)', (via, value) => {
    const input = startRename();
    fireEvent.change(input, { target: { value } });
    finish(input, via);
    act(() => debouncedSetHistory.flush());
    expect(name()).toBe('Layer 1');
    expect(screen.queryByRole('textbox', { name: /^Name of / })).toBeNull();
    expect(screen.getByRole('button', { name: 'Select Layer 1' })).toBeTruthy();
    expect(useEditorStore.getState().history).toHaveLength(1);
  });

  it('keeps M, F and digits in the focused rename field without firing shortcuts', async () => {
    const { invoke } = await import('@tauri-apps/api/core');
    const settings = useSettingsStore.getState();
    useSettingsStore.setState({
      appSettings: {
        ...settings.appSettings,
        keybinds: {
          toggle_mask_overlay: ['KeyM'],
          toggle_fullscreen: ['KeyF'],
          ...Object.fromEntries(Array.from({ length: 6 }, (_, digit) => [`rate_${digit}`, [`Digit${digit}`]]))
        }
      } as AppSettings
    });
    try {
      const input = startRename();
      renderHook(() =>
        useKeyboardShortcuts({
          sortedImageList: [],
          handleBackToLibrary: vi.fn(),
          handleDeleteSelected: vi.fn(),
          handleImageSelect: vi.fn(),
          handlePasteFiles: vi.fn(),
          handleZoomChange: vi.fn()
        })
      );
      const editor = useEditorStore.getState();
      const ui = useUIStore.getState();
      const calls = vi.mocked(invoke).mock.calls.length;
      let value = '';
      for (const key of ['m', 'f', '0', '1', '2', '3', '4', '5']) {
        const code = /\d/.test(key) ? `Digit${key}` : `Key${key.toUpperCase()}`;
        fireEvent.keyDown(input, { key, code });
        fireEvent.change(input, { target: { value: (value += key) } });
        fireEvent.keyUp(input, { key, code });
      }
      expect(input.value).toBe('mf012345');
      expect(document.activeElement).toBe(input);
      expect(useEditorStore.getState()).toBe(editor);
      expect(useUIStore.getState()).toBe(ui);
      expect(vi.mocked(invoke).mock.calls).toHaveLength(calls);
      // The shortcut listener is live: M works once the rename field closes.
      fireEvent.keyDown(input, { key: 'Enter', code: 'Enter' });
      fireEvent.keyDown(window, { key: 'm', code: 'KeyM' });
      expect(useEditorStore.getState().showMaskWithSelectTool).toBe(true);
    } finally {
      useSettingsStore.setState(settings);
    }
  });
});
