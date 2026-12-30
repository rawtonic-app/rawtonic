// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { elementName, findElements, handleQaRequest, snapshot } from './qaControl';
import { invoke } from '@tauri-apps/api/core';
import { useEditorStore } from '../store/useEditorStore';

vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(), listen: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('../hooks/useAiMasking', () => ({
  getTransformAdjustments: (adjustments: object) => ({ ...adjustments })
}));

function layout(element: Element, x: number, y: number, width: number, height: number) {
  element.getBoundingClientRect = () =>
    ({
      x,
      y,
      width,
      height,
      left: x,
      top: y,
      right: x + width,
      bottom: y + height,
      toJSON: () => ({})
    }) as DOMRect;
}

describe('QA control bridge', () => {
  beforeEach(() => {
    document.body.innerHTML = `
      <button id="export" title="Export photos">Export</button>
      <button id="icon" aria-label="Show mask"></button>
      <button id="hidden">Export later</button>
      <input id="search" placeholder="Search" value="sky" />
      <span id="plain">Not interactive</span>`;
    layout(document.getElementById('export')!, 10, 20, 100, 30);
    layout(document.getElementById('icon')!, 120, 20, 24, 24);
    layout(document.getElementById('search')!, 10, 60, 200, 24);
    layout(document.getElementById('plain')!, 10, 90, 50, 10);
  });
  afterEach(() => {
    document.body.innerHTML = '';
  });

  it('names elements as a user reads them', () => {
    expect(elementName(document.getElementById('icon')!)).toBe('Show mask');
    expect(elementName(document.getElementById('export')!)).toBe('Export photos');
    expect(elementName(document.getElementById('search')!)).toBe('Search');
  });

  it('lists visible interactive elements with their rectangles', () => {
    const names = findElements({}).map((match) => match.info.name);
    expect(names).toEqual(['Export photos', 'Show mask', 'Search']);
    const [exportButton] = findElements({ name: 'export' });
    expect(exportButton.info).toMatchObject({
      index: 0,
      tag: 'button',
      x: 10,
      y: 20,
      width: 100,
      height: 30
    });
    expect(findElements({ name: 'search', exact: true })[0].info.value).toBe('sky');
    expect(findElements({ name: 'expo', exact: true })).toHaveLength(0);
  });

  it('clicks the centre of a named element', async () => {
    const clicked = vi.fn();
    document.getElementById('icon')!.addEventListener('click', clicked);
    const result = await handleQaRequest('ui.click', { name: 'show mask' });
    expect(clicked).toHaveBeenCalledOnce();
    expect(result).toMatchObject({ x: 132, y: 32 });
    await expect(handleQaRequest('ui.click', { name: 'missing' })).rejects.toThrow(/no element/);
  });

  it('opens a context menu with the secondary button', async () => {
    const menu = vi.fn();
    const clicked = vi.fn();
    const icon = document.getElementById('icon')!;
    icon.addEventListener('contextmenu', (e) => menu((e as MouseEvent).button));
    icon.addEventListener('click', clicked);
    await handleQaRequest('ui.click', { name: 'show mask', button: 'right' });
    expect(menu).toHaveBeenCalledWith(2);
    expect(clicked).not.toHaveBeenCalled();
  });

  it('runs a timed range sequence and restores the value before releasing', async () => {
    const field = document.getElementById('search') as HTMLInputElement;
    field.type = 'range';
    field.min = '-5';
    field.max = '5';
    field.step = '.1';
    field.value = '.5';
    const inputs: string[] = [];
    field.addEventListener('input', () => inputs.push(field.value));
    const released = vi.fn(() => expect(Number(field.value)).toBe(0.5));
    field.addEventListener('mouseup', released);
    const result = await handleQaRequest('ui.range_sequence', {
      selector: '#search',
      values: [1, 2, -1],
      interval_ms: 4
    });
    expect(inputs).toEqual(['1', '2', '-1', '.5']);
    expect(released).toHaveBeenCalledOnce();
    expect(result).toMatchObject({ restored: true });
  });

  it.each([false, true])('releases the range pointer capture (interrupted: %s)', async (interrupted) => {
    const field = document.getElementById('search') as HTMLInputElement;
    field.type = 'range';
    let capturedPointer: number | undefined;
    field.setPointerCapture = (id) => {
      capturedPointer = id;
    };
    field.hasPointerCapture = (id) => capturedPointer === id;
    field.releasePointerCapture = (id) => {
      if (field.hasPointerCapture(id)) capturedPointer = undefined;
    };
    field.addEventListener('pointerdown', (event) => field.setPointerCapture((event as PointerEvent).pointerId));
    if (interrupted) field.addEventListener('input', () => field.remove(), { once: true });

    const sequence = handleQaRequest('ui.range_sequence', {
      selector: '#search',
      values: [1, 2],
      interval_ms: 4
    });
    expect(field.hasPointerCapture(1)).toBe(true);
    if (interrupted) await expect(sequence).rejects.toThrow('range was removed during the sequence');
    else await sequence;
    expect(field.hasPointerCapture(1)).toBe(false);
  });

  it('counts animation frames during a measured range sequence', async () => {
    const field = document.getElementById('search') as HTMLInputElement;
    field.type = 'range';
    field.min = '0';
    field.max = '5';
    field.value = '0';
    const result = await handleQaRequest('ui.range_sequence', {
      selector: '#search',
      values: [1, 2, 3, 4],
      interval_ms: 20,
      measure: true
    });
    expect(result).toMatchObject({ restored: true, drafts_shown: 0 });
    expect((result as { frames: number }).frames).toBeGreaterThan(0);
  });

  it('dispatches keys to the focused element', async () => {
    const pressed = vi.fn((event: KeyboardEvent) => event.altKey && event.key === 'm' && event.preventDefault());
    window.addEventListener('keydown', pressed);
    const result = await handleQaRequest('ui.key', {
      key: 'm',
      code: 'KeyM',
      modifiers: ['alt']
    });
    window.removeEventListener('keydown', pressed);
    expect(pressed).toHaveBeenCalledOnce();
    expect(result).toMatchObject({ defaultPrevented: true });
  });

  it('reads store values by path and waits for them', async () => {
    useEditorStore.setState({ hasRenderedFirstFrame: true });
    expect(
      await handleQaRequest('state.get', {
        path: 'editor.hasRenderedFirstFrame'
      })
    ).toBe(true);
    await expect(
      handleQaRequest('state.wait', {
        path: 'editor.hasRenderedFirstFrame',
        equals: true
      })
    ).resolves.toMatchObject({ value: true });
    await expect(handleQaRequest('state.get', { path: 'nope.x' })).rejects.toThrow(/unknown store/);
  });

  it('snapshots without functions, long arrays or deep nesting', () => {
    const value = {
      run: () => 1,
      list: [1, 2, 3, 4],
      deep: { a: { b: { c: 1 } } },
      bytes: new Uint8Array(8),
      set: new Set(['x'])
    };
    expect(snapshot(value, 2, 3)).toEqual({
      list: [1, 2, '[… 2 more]'],
      deep: { a: { b: '[…]' } },
      bytes: '[Uint8Array 8 bytes]',
      set: ['x']
    });
  });
});

describe('ai.object_click', () => {
  const photo = (over: object = {}) =>
    ({ path: '/QA/ZZZ.NEF', width: 6000, height: 4000, isReady: true, ...over }) as never;
  const open = (image: unknown, adjustments: object = {}) =>
    useEditorStore.setState({
      selectedImage: image as never,
      adjustments: {
        orientationSteps: 0,
        rotation: 0,
        flipHorizontal: false,
        flipVertical: false,
        ...adjustments
      } as never
    });
  afterEach(() => {
    vi.mocked(invoke).mockReset();
    useEditorStore.setState({ selectedImage: null });
  });

  it('asks the backend as a click on the photo does, at once, and reports the answer later', async () => {
    let answer!: (value: unknown) => void;
    vi.mocked(invoke).mockImplementation(() => new Promise((resolve) => (answer = resolve)));
    open(photo());
    const started = await handleQaRequest('ai.object_click', { x: 0.5, y: 0.25 });
    expect(started).toMatchObject({ status: 'running', prompt: { type: 'point', x: 3000, y: 1000 } });
    expect(invoke).toHaveBeenCalledWith(
      'generate_ai_subject_mask',
      expect.objectContaining({
        path: '/QA/ZZZ.NEF',
        startPoint: [3000, 1000],
        endPoint: [3000, 1000],
        prompts: [{ type: 'point', x: 3000, y: 1000 }],
        orientationSteps: 0
      })
    );
    await expect(handleQaRequest('ai.object_click', { x: 0.1, y: 0.1 })).rejects.toThrow(/still running/);
    expect(await handleQaRequest('ai.object_click_result', {})).toMatchObject({ status: 'running' });
    answer({ maskDataBase64: 'AAAA', startX: 3000 });
    await vi.waitFor(async () =>
      expect(await handleQaRequest('ai.object_click_result', {})).toMatchObject({
        status: 'done',
        answer_keys: ['maskDataBase64', 'startX']
      })
    );
    const done = (await handleQaRequest('ai.object_click_result', {})) as {
      elapsed_ms: number;
      ended_epoch_ms: number;
    };
    expect(done.elapsed_ms).toBeGreaterThanOrEqual(0);
    expect(done.ended_epoch_ms).toBeGreaterThanOrEqual(0);
  });

  it('draws a box in the turned photo and keeps a failure for the reader', async () => {
    vi.mocked(invoke).mockRejectedValue('waiting for memory gave up');
    open(photo(), { orientationSteps: 1 });
    await handleQaRequest('ai.object_click', { x: 0.1, y: 0.2, x2: 0.6, y2: 0.8 });
    expect(invoke).toHaveBeenCalledWith(
      'generate_ai_subject_mask',
      expect.objectContaining({
        startPoint: [400, 1200],
        endPoint: [2400, 4800],
        orientationSteps: 1,
        prompts: [{ type: 'box', startX: 400, startY: 1200, endX: 2400, endY: 4800 }]
      })
    );
    await vi.waitFor(async () =>
      expect(await handleQaRequest('ai.object_click_result', {})).toMatchObject({
        status: 'error',
        error: 'waiting for memory gave up'
      })
    );
  });

  it('refuses without a ready photo or with points outside the photo', async () => {
    useEditorStore.setState({ selectedImage: null });
    await expect(handleQaRequest('ai.object_click', { x: 0.5, y: 0.5 })).rejects.toThrow(/no photo/);
    open(photo({ isReady: false }));
    await expect(handleQaRequest('ai.object_click', { x: 0.5, y: 0.5 })).rejects.toThrow(/no photo/);
    open(photo());
    await expect(handleQaRequest('ai.object_click', { x: 1.5, y: 0.5 })).rejects.toThrow(/x must be/);
    await expect(handleQaRequest('ai.object_click', { x: 0.5, y: 0.5, x2: 0.7 })).rejects.toThrow(/y2 must be/);
    expect(invoke).not.toHaveBeenCalled();
  });
});

describe('dialog answers', () => {
  afterEach(() => handleQaRequest('dialog.clear', {}));

  it('queues paths, a cancel and lists for the next dialogs', async () => {
    expect(await handleQaRequest('dialog.answer', { path: '/QA/A.NEF' })).toEqual({ pending: 1 });
    expect(
      await handleQaRequest('dialog.answer', {
        paths: [null, ['/QA/B.NEF', '/QA/C.NEF']]
      })
    ).toEqual({ pending: 3 });
    expect(await handleQaRequest('dialog.state', {})).toEqual({
      pending: 3,
      asked: []
    });
  });

  it('refuses answers that are not paths', async () => {
    await expect(handleQaRequest('dialog.answer', {})).rejects.toThrow(/path must be/);
    await expect(handleQaRequest('dialog.answer', { path: 3 })).rejects.toThrow(/path must be/);
    await expect(handleQaRequest('dialog.answer', { paths: [[1]] })).rejects.toThrow(/paths must/);
    expect(await handleQaRequest('dialog.state', {})).toEqual({
      pending: 0,
      asked: []
    });
  });
});

it('reports Adjust scroll geometry and inert ancestors without changing scroll position', async () => {
  document.body.innerHTML = '<aside inert><div class="studio-tools-scroll" style="overflow:auto"></div></aside>';
  const scroll = document.querySelector('.studio-tools-scroll')!;
  Object.defineProperties(scroll, { clientHeight: { value: 200 }, scrollHeight: { value: 1200 } });
  scroll.scrollTop = 150;
  const result = (await handleQaRequest('ui.scroll_metrics', {})) as { ancestors: Record<string, unknown>[] };
  expect(result.ancestors[0]).toMatchObject({
    clientHeight: 200,
    scrollHeight: 1200,
    scrollTop: 150,
    overflow: 'auto',
    inert: false
  });
  expect(result.ancestors[1]).toMatchObject({ tag: 'aside', inert: true });
  expect(scroll.scrollTop).toBe(150);
  document.body.innerHTML = '';
  await expect(handleQaRequest('ui.scroll_metrics', {})).rejects.toThrow('not mounted');
});
