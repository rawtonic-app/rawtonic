// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { buildMenuSpec, type MenuNode } from './appMenu';
import {
  KEYBIND_DEFINITIONS,
  buildComboMap,
  conflictingActions,
  fieldOwnsKey,
  comboKeyChar,
  comboKeyLabels,
  formatCombo,
  eventCode,
  isSliderKeyAction,
  normalizeCombo,
  shortcutHint,
  sliderKeyLabel,
  sliderKeyMap,
  splitByView,
  validSliderKeyCombo
} from './keyboardUtils';
import { setLayoutChars } from './keyboardLayout';
import { paletteCommands } from './commandPalette';
import { bracketKeyLabels } from './bracketKeys';

describe('keybinds', () => {
  it.each([
    ['view_grid', ['KeyG']],
    ['view_loupe', ['KeyE']],
    ['view_develop', ['KeyD']],
    ['flag_pick', ['KeyP']],
    ['flag_unflag', ['KeyU']],
    ['flag_reject', ['KeyX']]
  ])('binds and rebinds %s through the shared table', (action, combo) => {
    expect(buildComboMap(null).get(combo.join('+'))).toContain(action);
    const rebound = buildComboMap({ [action as string]: ['ctrl', 'KeyF12'] });
    expect(rebound.get(combo.join('+')) ?? []).not.toContain(action);
    expect(rebound.get('ctrl+KeyF12')).toContain(action);
    expect(buildComboMap({ [action as string]: [] }).get(combo.join('+')) ?? []).not.toContain(action);
  });
  it('binds the culling keys and keeps earlier aliases', () => {
    const map = buildComboMap(null);
    for (const [key, action] of Object.entries({
      KeyP: 'flag_pick',
      KeyX: 'flag_reject',
      'shift+KeyX': 'flag_reject',
      KeyU: 'flag_unflag',
      Digit6: 'color_label_red',
      Digit7: 'color_label_yellow',
      Digit8: 'color_label_green',
      Digit9: 'color_label_blue',
      'shift+Digit5': 'color_label_purple',
      CapsLock: 'toggle_auto_advance',
      'alt+KeyX': 'toggle_proof_margin'
    }))
      expect(map.get(key)).toEqual([action]);
    for (let n = 0; n <= 5; n++) expect(map.get(`Digit${n}`)).toEqual([`rate_${n}`]);
  });
  it('bind Capture One keys with Lightroom aliases', () => {
    const map = buildComboMap(null);
    expect(map.get('KeyB')).toEqual(['tool_brush']);
    expect(map.get('KeyK')).toEqual(['tool_brush']);
    expect(map.get('KeyR')).toEqual(['tool_straighten']);
    // One before/after tool: Y toggles the split, a held \ peeks at the before.
    expect(map.get('KeyY')).toEqual(['toggle_split_view']);
    expect(map.get('Backslash')).toEqual(['show_original']);
    expect(map.get('shift+KeyY')).toEqual(['cycle_compare_mode']);
    expect(map.get('ctrl+shift+KeyC')).toEqual(['copy_adjustments']);
    expect(map.get('ctrl+shift+KeyE')).toEqual(['toggle_export']);
    expect(map.get('ctrl+KeyL')).toEqual(['auto_adjust']);
    expect(map.get('Period')).toEqual(['zoom_100']);
  });

  it('mark no default shortcut as conflicting, unassigned ones included', () => {
    expect([...conflictingActions(null)]).toEqual([]);
    expect([...conflictingActions({ tool_brush: ['KeyV'] })].sort()).toEqual(['tool_brush', 'tool_select']);
  });

  it('give T to the radial tool only (the Library EXIF overlay no longer exists)', () => {
    expect(buildComboMap(null).get('KeyT')).toEqual(['tool_radial']);
  });

  it('drop the defaults once the user assigns a key, and an empty key disables', () => {
    const map = buildComboMap({ tool_brush: ['KeyG'], view_grid: [], show_original: [] });
    expect(map.get('KeyG')).toEqual(['tool_brush']);
    expect(map.has('KeyB')).toBe(false);
    expect(map.has('KeyK')).toBe(false);
    expect(map.has('Backslash')).toBe(false);
  });

  it('keep every default key unique within a view', () => {
    const map = buildComboMap(null);
    const clashes = [...map].filter(([, actions]) => {
      // Library-only and Develop-only actions may share a key.
      return actions.length > 1 && !splitByView(actions);
    });
    expect(clashes).toEqual([]);
  });

  it("lists the user's own bindings before defaults on one key, in table order", () => {
    // A key assigned before an action took it as its default keeps working:
    // the first action that can act runs, so the user's comes first (G53).
    const map = buildComboMap({ auto_adjust: ['ctrl', 'shift', 'KeyN'] });
    expect(map.get('ctrl+shift+KeyN')).toEqual(['auto_adjust', 'new_snapshot']);
    // Two bindings of the user's keep the table's order, as they had it.
    const both = buildComboMap({
      auto_adjust: ['ctrl', 'shift', 'KeyJ'],
      auto_white_balance: ['ctrl', 'shift', 'KeyJ']
    });
    expect(both.get('ctrl+shift+KeyJ')).toEqual(['auto_adjust', 'auto_white_balance']);
    // Without a binding of the user's, the table's order stays.
    expect(buildComboMap(null).get('ctrl+shift+KeyN')).toEqual(['new_snapshot']);
  });

  it('bind every default and alias combo of an action once', () => {
    const combos = KEYBIND_DEFINITIONS.flatMap((d) =>
      [d.defaultCombo, ...(d.aliasCombos ?? [])].filter((c) => c.length > 0).map((c) => `${d.action}:${c.join('+')}`)
    );
    expect(combos.length).toBe(new Set(combos).size);
    const actions = KEYBIND_DEFINITIONS.map((d) => d.action);
    expect(actions.length).toBe(new Set(actions).size);
  });

  it('format hints for tooltips', () => {
    expect(shortcutHint('toggle_split_view', null, 'macos')).toBe('Y');
    expect(shortcutHint('show_original', null, 'macos')).toBe('\\');
    expect(shortcutHint('tool_brush', null, 'macos')).toBe('B');
    expect(shortcutHint('toggle_export', null, 'macos')).toBe('⇧⌘E');
    expect(shortcutHint('toggle_export', null, 'windows')).toBe('Ctrl+Shift+E');
    expect(shortcutHint('copy_files', null, 'macos')).toBeNull();
  });

  it('names a dead key by the mark on its keycap, not by its US place (ROT1)', () => {
    // Swiss German: the keycap at the US "]" place prints ¨; "]" there would send the user
    // looking for a key the keyboard does not show.
    setLayoutChars(
      new Map([
        ['BracketRight', '¨'],
        ['BracketLeft', 'ü'],
        ['Equal', '^'],
        ['Minus', "'"]
      ])
    );
    try {
      expect(formatCombo(['BracketRight'], 'windows')).toBe('¨');
      expect(formatCombo(['BracketLeft'], 'windows')).toBe('Ü');
      expect(formatCombo(['Equal'], 'windows')).toBe('^');
      expect(comboKeyChar('BracketRight')).toBe('¨');
      // Zoom In (⌘/Ctrl with Equal) reads + everywhere, also key by key in Preferences.
      expect(shortcutHint('zoom_in', null, 'windows')).toBe('Ctrl++');
      expect(comboKeyLabels(['ctrl', 'Equal'], 'windows')).toEqual(['Ctrl', '+']);
      expect(comboKeyLabels(['ctrl', 'Equal'], 'macos')).toEqual(['⌘', '+']);
      expect(comboKeyLabels(['Equal'], 'windows')).toEqual(['^']);
      expect(comboKeyLabels(['BracketRight'], 'windows')).toEqual(['¨']);
      // A recorded Ctrl+Shift+' (the key beside 0) is that physical key: matching keeps the Shift,
      // so it must not read "-" (pressing the hyphen key would not run it).
      const shiftedApostrophe = new KeyboardEvent('keydown', {
        code: 'Minus',
        key: '?',
        ctrlKey: true,
        shiftKey: true
      });
      expect(normalizeCombo(shiftedApostrophe, 'windows')).toEqual(['ctrl', 'shift', 'Minus']);
      expect(comboKeyLabels(['ctrl', 'shift', 'Minus'], 'windows')).toEqual(['Ctrl', 'Shift', "'"]);
      expect(formatCombo(['ctrl', 'shift', 'Minus'], 'windows')).toBe("Ctrl+Shift+'");
      expect(formatCombo(['ctrl', 'shift', 'Minus'], 'macos')).toBe("⇧⌘'");
      expect(comboKeyLabels(['ctrl', 'Minus'], 'windows')).toEqual(['Ctrl', '-']);
    } finally {
      setLayoutChars(new Map());
    }
  });

  it('names punctuation as the keyboard layout types it, and zooms with ⌘+ and ⌘- on every layout', () => {
    setLayoutChars(
      new Map([
        ['Quote', 'ä'],
        ['Equal', '´'],
        ['BracketRight', '+'],
        ['Slash', '-']
      ])
    );
    try {
      expect(formatCombo(['ctrl', 'Quote'], 'windows')).toBe('Ctrl+Ä');
      expect(formatCombo(['ctrl', 'Equal'], 'macos')).toBe('⌘+');
      expect(formatCombo(['BracketRight'], 'windows')).toBe('+');
    } finally {
      setLayoutChars(new Map());
    }
    const key = (init: KeyboardEventInit) => normalizeCombo(new KeyboardEvent('keydown', init), 'macos');
    // German ⌘+ (its own key), US ⌘⇧= and Swiss ⌘⇧1 all zoom in.
    expect(key({ code: 'BracketRight', key: '+', metaKey: true })).toEqual(['ctrl', 'Equal']);
    expect(key({ code: 'Equal', key: '+', metaKey: true, shiftKey: true })).toEqual(['ctrl', 'Equal']);
    expect(key({ code: 'Digit1', key: '+', metaKey: true, shiftKey: true })).toEqual(['ctrl', 'Equal']);
    expect(key({ code: 'Slash', key: '-', metaKey: true })).toEqual(['ctrl', 'Minus']);
    // Without ⌘ the key keeps its place (German + is rotate right's ]).
    expect(key({ code: 'BracketRight', key: '+' })).toEqual(['BracketRight']);
  });

  it('names the keys as the keycaps of the UI language read (Entf, Leertaste), English elsewhere', () => {
    expect(formatCombo(['Delete'], 'windows')).toBe('Delete');
    expect(formatCombo(['Delete'], 'windows', 'de')).toBe('Entf');
    expect(formatCombo(['ctrl', 'Space'], 'linux', 'de-DE')).toBe('Strg+Leertaste');
    expect(formatCombo(['Space'], 'linux', 'fr')).toBe('Espace');
    expect(shortcutHint('toggle_export', null, 'windows', 'de')).toBe('Strg+Umschalt+E');
  });
});

describe.each([
  {
    layout: 'German QWERTZ',
    chars: { BracketLeft: 'ü', BracketRight: '+', Equal: '´', KeyY: 'z', KeyZ: 'y' },
    left: { key: 'ü', label: 'Ü' },
    right: { key: '+', label: '+' }
  },
  {
    layout: 'Swiss German QWERTZ',
    // The dead ¨ key is named by its own mark, never by the US "]" (WUIWIN1: "Ü" beside "]").
    chars: { BracketLeft: 'ü', BracketRight: '¨', Equal: '^', KeyY: 'z', KeyZ: 'y' },
    left: { key: 'ü', label: 'Ü' },
    right: { key: '¨', label: '¨' }
  },
  {
    layout: 'US',
    chars: { BracketLeft: '[', BracketRight: ']', Equal: '=' },
    left: { key: '[', label: '[' },
    right: { key: ']', label: ']' }
  },
  {
    layout: 'Brazilian ABNT2',
    // The dead acute key is beside a plain "[" key, so "[" would be ambiguous.
    chars: { BracketLeft: '´', BracketRight: '[', Backslash: ']' },
    left: { key: '´', label: '´' },
    right: { key: '[', label: '[' }
  }
])('$layout menu shortcuts', ({ chars, left, right }) => {
  beforeEach(() => setLayoutChars(new Map(Object.entries(chars))));
  afterEach(() => setLayoutChars(new Map()));

  const items = (nodes: MenuNode[]): Extract<MenuNode, { kind: 'item' }>[] =>
    nodes.flatMap((node) => (node.kind === 'item' ? [node] : node.kind === 'submenu' ? items(node.items) : []));

  const menuItems = (platform: 'macos' | 'windows') =>
    items(
      buildMenuSpec(
        (key) => (typeof key === 'string' ? key : key[0]),
        null,
        () => true,
        'Rawtonic',
        {},
        platform
      ).spec.menus
    );

  it.each([
    ['rotate_left', { key: left.key }, left.label, left.label],
    ['rotate_right', { key: right.key }, right.label, right.label],
    ['stack_move_up', { key: left.key, shift: true }, `⇧${left.label}`, `Shift+${left.label}`],
    ['stack_move_down', { key: right.key, shift: true }, `⇧${right.label}`, `Shift+${right.label}`],
    ['stack_move_top', { key: 's', shift: true }, '⇧S', 'Shift+S'],
    ['stack_unstack', { key: 'g', command: true, shift: true }, '⇧⌘G', 'Ctrl+Shift+G']
  ] as const)('keeps the native equivalent and display labels for %s', (command, shortcut, macLabel, windowsLabel) => {
    const id = `cmd:${command}`;
    const macItem = menuItems('macos').find((item) => item.id === id);
    expect(macItem?.shortcut).toEqual(shortcut);
    expect(macItem?.shortcutLabel).toBe(macLabel);
    expect(menuItems('windows').find((item) => item.id === id)?.shortcutLabel).toBe(windowsLabel);
  });

  it.each([
    ['macos', '⇧'],
    ['windows', 'Shift+']
  ] as const)('names the same keycaps in the palette, tooltips and brush hints on %s', (platform, shift) => {
    const palette = paletteCommands(
      (key) => (typeof key === 'string' ? key : key[0]),
      null,
      platform,
      () => true
    );
    const shortcut = (id: string) => palette.find((command) => command.id === id)?.shortcut;
    expect(shortcut('rotate_left')).toBe(left.label);
    expect(shortcut('rotate_right')).toBe(right.label);
    expect(shortcut('stack_move_up')).toBe(`${shift}${left.label}`);
    expect(shortcut('stack_move_down')).toBe(`${shift}${right.label}`);
    expect(shortcutHint('rotate_left', null, platform)).toBe(left.label);
    expect(shortcutHint('rotate_right', null, platform)).toBe(right.label);
    expect(bracketKeyLabels(platform)).toEqual({ smaller: left.label, larger: right.label });
    // Preferences names the keys one by one in the combo's context: Zoom In stays +.
    expect(comboKeyLabels(['BracketLeft'], platform)).toEqual([left.label]);
    expect(comboKeyLabels(['shift', 'BracketRight'], platform)).toEqual(['Shift', right.label]);
    expect(comboKeyLabels(['ctrl', 'Equal'], platform)).toEqual([platform === 'macos' ? '⌘' : 'Ctrl', '+']);
    expect(shortcut('zoom_in')).toBe(platform === 'macos' ? '⌘+' : 'Ctrl++');
  });

  it.each(['macos', 'windows'] as const)('shows distinct Rotate labels on %s', (platform) => {
    const menu = menuItems(platform);
    const leftLabel = menu.find((item) => item.id === 'cmd:rotate_left')?.shortcutLabel;
    const rightLabel = menu.find((item) => item.id === 'cmd:rotate_right')?.shortcutLabel;
    expect(leftLabel).toBeTruthy();
    expect(rightLabel).toBeTruthy();
    expect(leftLabel).not.toBe(rightLabel);
  });
});

describe('fieldOwnsKey with a command key', () => {
  it('lets ⌘/Ctrl combos pass a select or checkbox but not a text field', () => {
    const select = document.createElement('select');
    const check = document.createElement('input');
    check.type = 'checkbox';
    const text = document.createElement('input');
    const area = document.createElement('textarea');
    document.body.append(select, check, text, area);
    expect(fieldOwnsKey(select, 'KeyZ')).toBe(true);
    expect(fieldOwnsKey(select, 'KeyZ', true)).toBe(false);
    expect(fieldOwnsKey(check, 'KeyZ', true)).toBe(false);
    expect(fieldOwnsKey(text, 'KeyZ', true)).toBe(true);
    expect(fieldOwnsKey(area, 'KeyZ', true)).toBe(true);
  });
});

describe('the slash key on other layouts', () => {
  const press = (init: KeyboardEventInit) => normalizeCombo(new KeyboardEvent('keydown', init));
  it('is Slash on a US layout and on German Shift+7 (the key it produces)', () => {
    expect(press({ key: '/', code: 'Slash' })).toEqual(['Slash']);
    expect(press({ key: '/', code: 'Digit7', shiftKey: true })).toEqual(['Slash']);
    expect(press({ key: '&', code: 'Digit7', shiftKey: true })).toEqual(['shift', 'Digit7']);
    expect(press({ key: '7', code: 'Digit7' })).toEqual(['Digit7']);
  });
});

describe('Option/Alt letters on other layouts', () => {
  const press = (init: KeyboardEventInit & { keyCode?: number }) => {
    const event = new KeyboardEvent('keydown', init);
    if (init.keyCode !== undefined) Object.defineProperty(event, 'keyCode', { value: init.keyCode });
    return normalizeCombo(event);
  };
  it('are the letter the key types (keyCode), not its place: Y and Z swap on QWERTZ', () => {
    // ⌥Y on a Swiss/German Mac: the Y key sits where US has Z, ⌥ types Ω.
    expect(press({ key: 'Ω', code: 'KeyZ', altKey: true, keyCode: 89 })).toEqual(['alt', 'KeyY']);
    expect(press({ key: '¥', code: 'KeyY', altKey: true, keyCode: 89 })).toEqual(['alt', 'KeyY']);
    // Without a letter keyCode: the key's place, as before.
    expect(press({ key: '≈', code: 'KeyX', altKey: true })).toEqual(['alt', 'KeyX']);
  });
});

it('binds a direct key per before/after mode beside Y and Shift+Y', () => {
  const map = buildComboMap(null);
  expect(map.get('ctrl+shift+KeyY')).toEqual(['compare_left_right']);
  expect(map.get('alt+KeyY')).toEqual(['compare_top_bottom']);
  expect(map.get('shift+alt+KeyY')).toEqual(['compare_side_by_side']);
});

it('binds both Windows redo conventions and the export and settings shortcuts', () => {
  const map = buildComboMap(null);
  expect(map.get('ctrl+KeyY')).toEqual(['redo']);
  expect(map.get('ctrl+shift+KeyZ')).toEqual(['redo']);
  expect(map.get('ctrl+shift+KeyE')).toEqual(['toggle_export']);
  for (const suffix of ['KeyC', 'shift+KeyC']) expect(map.get(`ctrl+${suffix}`)).toEqual(['copy_adjustments']);
  for (const suffix of ['KeyV', 'shift+KeyV']) expect(map.get(`ctrl+${suffix}`)).toEqual(['paste_adjustments']);
});

// RATE2: Windows SendInput without a scan code, a character injected as Unicode
// (on-screen keyboards, remote desktop, AutoHotkey) arrive with an empty code:
// the rating keys 1–5 did nothing in a fast keyboard cull while P/X worked.
describe('keys without their physical code', () => {
  const press = (init: KeyboardEventInit) => normalizeCombo(new KeyboardEvent('keydown', init), 'windows', true);
  it('rates with the digit the key typed', () => {
    for (const digit of ['0', '1', '2', '3', '4', '5', '9']) {
      expect(press({ key: digit, code: '' })).toEqual([`Digit${digit}`]);
      expect(press({ key: digit, code: 'Unidentified' })).toEqual([`Digit${digit}`]);
    }
  });
  it('steps, deletes and jumps with the named keys', () => {
    for (const key of ['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Home', 'End', 'Delete', 'Escape', 'F7']) {
      expect(press({ key, code: '' })).toEqual([key]);
    }
    expect(eventCode({ key: 'Enter', code: '' })).toBe('Enter');
    expect(eventCode({ key: ' ', code: '' })).toBe('Space');
  });
  it('takes brackets and the comma by what they typed', () => {
    expect(press({ key: '[', code: '' })).toEqual(['BracketLeft']);
    expect(press({ key: ']', code: '' })).toEqual(['BracketRight']);
    expect(press({ key: ',', code: '' })).toEqual(['Comma']);
  });
  it('keeps modifiers and the physical code when there is one', () => {
    expect(press({ key: '3', code: '', ctrlKey: true })).toEqual(['ctrl', 'Digit3']);
    // German Shift+7 types '/', AZERTY's 1 key types '&': the place counts.
    expect(press({ key: '&', code: 'Digit1' })).toEqual(['Digit1']);
    // A shifted digit's character is not a digit: nothing is guessed.
    expect(press({ key: '!', code: '', shiftKey: true })).toEqual(['shift']);
  });
});

it('binds Z to the zoom toggle and ⌥⇧⌘E to Export with Previous, each alone on its key (ZOOM-Z, EXP-PREV)', () => {
  const map = buildComboMap(null);
  expect(map.get('KeyZ')).toEqual(['zoom_toggle']);
  expect(map.get('ctrl+shift+alt+KeyE')).toEqual(['export_previous']);
  // Undo and redo keep ⌘Z and ⇧⌘Z; Export keeps ⇧⌘E.
  expect(map.get('ctrl+KeyZ')).toEqual(['undo']);
  expect(map.get('ctrl+shift+KeyE')).toEqual(['toggle_export']);
});

// SLK2 (G53): Slider Keys are holds that share their letters with the taps.
describe('Slider Keys', () => {
  const sliderActions = () => KEYBIND_DEFINITIONS.filter((def) => isSliderKeyAction(def.action));

  it('hold Q W E R A S D F Z and T by default; Tint, Vibrance, Structure and Dehaze are free', () => {
    const map = sliderKeyMap(null);
    expect(Object.fromEntries(map)).toEqual({
      KeyQ: 'slider_exposure',
      KeyW: 'slider_contrast',
      KeyE: 'slider_brightness',
      KeyR: 'slider_saturation',
      KeyA: 'slider_highlights',
      KeyS: 'slider_shadows',
      KeyD: 'slider_whites',
      KeyF: 'slider_blacks',
      KeyZ: 'slider_clarity',
      KeyT: 'slider_temperature'
    });
    for (const name of ['tint', 'vibrance', 'structure', 'dehaze'])
      expect(KEYBIND_DEFINITIONS.find((def) => def.action === `slider_${name}`)?.defaultCombo).toEqual([]);
  });

  it('are no tap shortcuts: the tap map and the conflict check leave the shared letters alone', () => {
    const map = buildComboMap(null);
    expect(sliderActions().length).toBe(14);
    expect([...map.values()].flat().filter(isSliderKeyAction)).toEqual([]);
    expect(map.get('KeyQ')).toEqual(['tool_spot']);
    expect(map.get('KeyT')).toEqual(['tool_radial']);
    expect(conflictingActions(null).size).toBe(0);
  });

  it('conflict only with each other, in the shortcut editor too', () => {
    const own = { slider_tint: ['KeyQ'] };
    expect(conflictingActions(own)).toEqual(new Set(['slider_exposure', 'slider_tint']));
    expect(sliderKeyMap(own).get('KeyQ')).toBe('slider_tint');
    // A key the user took first wins over a default, whatever the table's order.
    expect(sliderKeyMap({ slider_vibrance: ['KeyW'] }).get('KeyW')).toBe('slider_vibrance');
    // Moving a slider away frees its old letter.
    expect(sliderKeyMap({ slider_exposure: ['KeyK'] }).has('KeyQ')).toBe(false);
    expect(sliderKeyMap({ slider_exposure: [] }).has('KeyQ')).toBe(false);
  });

  it('start only on a plain letter, never on P, U, X, digits, arrows or with a modifier', () => {
    expect(validSliderKeyCombo(['KeyK'])).toBe(true);
    for (const combo of [
      ['KeyP'],
      ['KeyU'],
      ['KeyX'],
      ['Digit1'],
      ['ArrowUp'],
      ['shift', 'KeyK'],
      ['ctrl', 'KeyK'],
      []
    ])
      expect(validSliderKeyCombo(combo)).toBe(false);
    // A hand-edited settings file cannot make a hold of them either.
    expect(sliderKeyMap({ slider_tint: ['KeyX'], slider_dehaze: ['ctrl', 'KeyK'] }).has('KeyX')).toBe(false);
    expect([...sliderKeyMap({ slider_dehaze: ['ctrl', 'KeyK'] }).keys()]).not.toContain('ctrl');
  });

  it("name their key by its keycap: Z where a QWERTZ keyboard types it, A on an AZERTY keyboard's Q place", () => {
    expect(sliderKeyLabel('clarity', null, 'macos', 'de')).toBe('Z');
    expect(sliderKeyLabel('exposure', null, 'windows', 'en')).toBe('Q');
    expect(sliderKeyLabel('tint', null, 'windows', 'en')).toBeNull();
    expect(sliderKeyLabel('tint', { slider_tint: ['KeyK'] }, 'windows', 'en')).toBe('K');
    expect(sliderKeyLabel('exposure', { slider_exposure: [] }, 'windows', 'en')).toBeNull();
    // The key at the QWERTZ Y place types z: it holds what Z holds, as its tap does.
    const press = (key: string, code: string) => normalizeCombo(new KeyboardEvent('keydown', { key, code }), 'windows');
    expect(sliderKeyMap(null).get(press('z', 'KeyY')[0])).toBe('slider_clarity');
    // AZERTY's Q place types a.
    expect(sliderKeyMap(null).get(press('a', 'KeyQ')[0])).toBe('slider_highlights');
    // Another script holds by place.
    expect(sliderKeyMap(null).get(press('й', 'KeyQ')[0])).toBe('slider_exposure');
  });
});
