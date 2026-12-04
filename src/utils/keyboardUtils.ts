import { layoutChars } from './keyboardLayout';

export interface KeybindDefinition {
  action: string;
  description: string;
  defaultCombo: string[];
  /** Further default combos (another editor's key for the same action);
   * dropped once the user assigns their own combo. */
  aliasCombos?: string[][];
  section: 'library' | 'tools' | 'view' | 'rating' | 'panels' | 'editing' | 'sliders';
}

export interface KeybindSection {
  id: KeybindDefinition['section'];
  label: string;
}

export const KEYBIND_SECTIONS: KeybindSection[] = [
  { id: 'library', label: 'settings.keybinds.sections.library' },
  { id: 'tools', label: 'settings.keybinds.sections.tools' },
  { id: 'editing', label: 'settings.keybinds.sections.editing' },
  { id: 'sliders', label: 'settings.keybinds.sections.sliders' },
  { id: 'view', label: 'settings.keybinds.sections.view' },
  { id: 'rating', label: 'settings.keybinds.sections.rating' },
  { id: 'panels', label: 'settings.keybinds.sections.panels' }
];

export const KEYBIND_DEFINITIONS: KeybindDefinition[] = [
  {
    action: 'command_palette',
    description: 'appMenu.items.command_palette',
    defaultCombo: ['ctrl', 'shift', 'KeyP'],
    section: 'view'
  },
  // The activity centre (top bar): free in Lightroom and Capture One.
  {
    action: 'show_activity',
    description: 'appMenu.items.show_activity',
    defaultCombo: ['ctrl', 'alt', 'KeyA'],
    section: 'view'
  },
  { action: 'view_grid', description: 'appMenu.items.view_grid', defaultCombo: ['KeyG'], section: 'view' },
  { action: 'view_loupe', description: 'appMenu.items.view_loupe', defaultCombo: ['KeyE'], section: 'library' },
  // Stacks (Lightroom's keys): ⌘G groups, ⇧⌘G unstacks, S collapses or
  // expands the selected stack (S is the crop tool in Develop), ⇧S moves
  // the selected member to the top.
  {
    action: 'stack_group',
    description: 'appMenu.items.stack_group',
    defaultCombo: ['ctrl', 'KeyG'],
    section: 'library'
  },
  {
    action: 'stack_unstack',
    description: 'appMenu.items.stack_unstack',
    defaultCombo: ['ctrl', 'shift', 'KeyG'],
    section: 'library'
  },
  { action: 'stack_toggle', description: 'appMenu.items.stack_toggle', defaultCombo: ['KeyS'], section: 'library' },
  // ⇧S: soft proofing in Develop.
  {
    action: 'stack_move_top',
    description: 'appMenu.items.stack_move_top',
    defaultCombo: ['shift', 'KeyS'],
    section: 'library'
  },
  // ⇧[ and ⇧] move a member up or down in its stack; Split Stack is the menu.
  {
    action: 'stack_move_up',
    description: 'appMenu.items.stack_move_up',
    defaultCombo: ['shift', 'BracketLeft'],
    section: 'library'
  },
  {
    action: 'stack_move_down',
    description: 'appMenu.items.stack_move_down',
    defaultCombo: ['shift', 'BracketRight'],
    section: 'library'
  },
  { action: 'view_develop', description: 'appMenu.items.view_develop', defaultCombo: ['KeyD'], section: 'view' },
  // Lightroom's Create Virtual Copy key (hooks/useVirtualCopyCommand).
  {
    action: 'virtual_copy',
    description: 'appMenu.items.virtual_copy',
    defaultCombo: ['ctrl', 'Quote'],
    section: 'library'
  },
  {
    action: 'toggle_auto_advance',
    description: 'settings.general.autoAdvance',
    defaultCombo: ['CapsLock'],
    section: 'rating'
  },
  { action: 'flag_pick', description: 'appMenu.items.flag_pick', defaultCombo: ['KeyP'], section: 'rating' },
  { action: 'flag_unflag', description: 'appMenu.items.flag_unflag', defaultCombo: ['KeyU'], section: 'rating' },
  {
    action: 'flag_reject',
    description: 'appMenu.items.flag_reject',
    defaultCombo: ['KeyX'],
    aliasCombos: [['shift', 'KeyX']],
    section: 'rating'
  },

  {
    action: 'open_image',
    description: 'settings.keybinds.actions.open_image',
    defaultCombo: ['Enter'],
    section: 'library'
  },
  {
    action: 'copy_files',
    description: 'settings.keybinds.actions.copy_files',
    // ⇧⌘C/⇧⌘V copy adjustments in Capture One and Lightroom.
    defaultCombo: [],
    section: 'library'
  },
  {
    action: 'paste_files',
    description: 'settings.keybinds.actions.paste_files',
    defaultCombo: [],
    section: 'library'
  },
  {
    action: 'copy_image_path',
    description: 'settings.keybinds.actions.copy_image_path',
    // Finder's "Copy as Pathname"; ⌘L is Capture One's Auto adjust.
    defaultCombo: ['ctrl', 'alt', 'KeyC'],
    section: 'library'
  },
  {
    action: 'select_all',
    description: 'settings.keybinds.actions.select_all',
    defaultCombo: ['ctrl', 'KeyA'],
    section: 'library'
  },
  {
    // Capture One's Move to Selects Folder (sessions).
    action: 'move_to_selects',
    description: 'settings.keybinds.actions.move_to_selects',
    defaultCombo: ['ctrl', 'KeyJ'],
    section: 'library'
  },
  {
    action: 'delete_selected',
    description: 'settings.keybinds.actions.delete_selected',
    defaultCombo: ['Delete'],
    section: 'library'
  },
  {
    // Lightroom's Remove from Catalog and Capture One's Remove from
    // Catalog: the file stays on disk (RFL1).
    action: 'remove_from_library',
    description: 'settings.keybinds.actions.remove_from_library',
    defaultCombo: ['alt', 'Delete'],
    section: 'library'
  },
  {
    action: 'preview_prev',
    description: 'settings.keybinds.actions.preview_prev',
    defaultCombo: ['ArrowLeft'],
    section: 'library'
  },
  {
    action: 'preview_next',
    description: 'settings.keybinds.actions.preview_next',
    defaultCombo: ['ArrowRight'],
    section: 'library'
  },
  {
    action: 'zoom_in_step',
    description: 'settings.keybinds.actions.zoom_in_step',
    defaultCombo: ['ArrowUp'],
    section: 'view'
  },
  {
    action: 'zoom_out_step',
    description: 'settings.keybinds.actions.zoom_out_step',
    defaultCombo: ['ArrowDown'],
    section: 'view'
  },
  {
    action: 'cycle_zoom',
    description: 'settings.keybinds.actions.cycle_zoom',
    defaultCombo: ['Space'],
    section: 'view'
  },
  // Lightroom's zoom toggle: fit ↔ the zoom level chosen last (100 % first).
  {
    action: 'zoom_toggle',
    description: 'settings.keybinds.actions.zoom_toggle',
    defaultCombo: ['KeyZ'],
    section: 'view'
  },
  {
    action: 'zoom_in',
    description: 'settings.keybinds.actions.zoom_in',
    defaultCombo: ['ctrl', 'Equal'],
    section: 'view'
  },
  {
    action: 'zoom_out',
    description: 'settings.keybinds.actions.zoom_out',
    defaultCombo: ['ctrl', 'Minus'],
    section: 'view'
  },
  {
    action: 'zoom_fit',
    description: 'settings.keybinds.actions.zoom_fit',
    defaultCombo: ['ctrl', 'Digit0'],
    aliasCombos: [['Comma']],
    section: 'view'
  },
  {
    action: 'zoom_100',
    description: 'settings.keybinds.actions.zoom_100',
    defaultCombo: ['ctrl', 'Digit1'],
    aliasCombos: [['Period']],
    section: 'view'
  },
  {
    // Capture One's R, G, B under the pointer in the viewer bar; no key
    // by default (every free letter is taken), assignable.
    action: 'toggle_pointer_readout',
    description: 'settings.keybinds.actions.toggle_pointer_readout',
    defaultCombo: [],
    section: 'view'
  },
  {
    // Fit leaves a margin around the photograph.
    action: 'toggle_proof_margin',
    description: 'settings.keybinds.actions.toggle_proof_margin',
    defaultCombo: ['alt', 'KeyX'],
    section: 'view'
  },
  {
    action: 'dock_filmstrip_bottom',
    description: 'settings.keybinds.actions.dock_filmstrip_bottom',
    defaultCombo: [],
    section: 'view'
  },
  {
    action: 'dock_filmstrip_left',
    description: 'settings.keybinds.actions.dock_filmstrip_left',
    defaultCombo: [],
    section: 'view'
  },
  {
    action: 'dock_filmstrip_right',
    description: 'settings.keybinds.actions.dock_filmstrip_right',
    defaultCombo: [],
    section: 'view'
  },
  {
    // Lightroom's Survey key: the selected photographs side by side.
    action: 'toggle_multi_view',
    description: 'settings.keybinds.actions.toggle_multi_view',
    defaultCombo: ['KeyN'],
    section: 'view'
  },
  {
    // Next to N (the multi view): the zoom lock of its photographs.
    action: 'toggle_zoom_lock',
    description: 'settings.keybinds.actions.toggle_zoom_lock',
    defaultCombo: ['shift', 'KeyN'],
    section: 'view'
  },
  {
    // Capture One's keys for its compare variant: ⇧Return pins, ⌘Return clears.
    action: 'pin_reference',
    description: 'settings.keybinds.actions.pin_reference',
    defaultCombo: ['shift', 'Enter'],
    section: 'view'
  },
  {
    action: 'clear_reference',
    description: 'settings.keybinds.actions.clear_reference',
    defaultCombo: ['ctrl', 'Enter'],
    section: 'view'
  },
  {
    // Lightroom's F: the photograph alone on the viewer background, from the
    // Library and Develop (one key; Capture One needs several commands for
    // its viewer only). Esc or F leaves it.
    action: 'toggle_fullscreen',
    description: 'settings.keybinds.actions.toggle_fullscreen',
    defaultCombo: ['KeyF'],
    section: 'view'
  },
  {
    // A second window with the photograph live (Lightroom's Secondary
    // Display, Capture One's Viewer); ⇧F as in RapidRAW, free here.
    action: 'toggle_second_window',
    description: 'settings.keybinds.actions.toggle_second_window',
    defaultCombo: ['shift', 'KeyF'],
    section: 'view'
  },
  {
    // The window's full screen with the interface as it is. macOS: also
    // ⌃⌘F and View ▸ Enter Full Screen (the system menu); F11 elsewhere.
    action: 'toggle_window_fullscreen',
    description: 'settings.keybinds.actions.toggle_window_fullscreen',
    defaultCombo: ['F11'],
    section: 'view'
  },
  {
    // Toggle the last compare orientation (Y).
    action: 'toggle_split_view',
    description: 'settings.keybinds.actions.toggle_split_view',
    defaultCombo: ['KeyY'],
    section: 'view'
  },
  {
    action: 'cycle_compare_mode',
    description: 'settings.keybinds.actions.cycle_compare_mode',
    defaultCombo: ['shift', 'KeyY'],
    section: 'view'
  },
  // One key per before/after mode (Lightroom has one each: ⇧Y, ⌥Y, Y),
  // beside the cycle (⇧Y) and the toggle of the last mode (Y, as Capture
  // One's Y): the key shows that mode, again turns before/after off. ⌥Y is
  // Lightroom's top/bottom key; the others are the free ones beside it.
  {
    action: 'compare_left_right',
    description: 'settings.keybinds.actions.compare_left_right',
    defaultCombo: ['ctrl', 'shift', 'KeyY'],
    section: 'view'
  },
  {
    action: 'compare_top_bottom',
    description: 'settings.keybinds.actions.compare_top_bottom',
    defaultCombo: ['alt', 'KeyY'],
    section: 'view'
  },
  {
    action: 'compare_side_by_side',
    description: 'settings.keybinds.actions.compare_side_by_side',
    defaultCombo: ['shift', 'alt', 'KeyY'],
    section: 'view'
  },
  {
    // Held down: the whole photograph before, until the key is released
    // (Lightroom's backslash). Works with and without the split.
    action: 'show_original',
    description: 'settings.keybinds.actions.show_original',
    defaultCombo: ['Backslash'],
    section: 'view'
  },
  {
    // Lightroom's \ as a toggle: the whole photograph before until pressed
    // again (or an edit). ⌘\ / Ctrl+\ is free in Lightroom and Capture One;
    // the held \ stays the quick look.
    action: 'toggle_original',
    description: 'settings.keybinds.actions.toggle_original',
    defaultCombo: ['ctrl', 'Backslash'],
    section: 'view'
  },
  {
    // Lightroom's J: highlight and shadow clipping warnings in the viewer.
    action: 'toggle_clipping',
    description: 'settings.keybinds.actions.toggle_clipping',
    defaultCombo: ['KeyJ'],
    section: 'view'
  },
  {
    action: 'cycle_surroundings',
    description: 'settings.keybinds.actions.cycle_surroundings',
    defaultCombo: ['shift', 'KeyL'],
    section: 'view'
  },
  {
    // The camera's own JPEG in the edit's place (utils/cameraPreview). A
    // toggle beside \ (before/after), as Lightroom's \ is one: a long look
    // needs no held key; the key again or Esc returns to the edit, and it
    // never edits. Every letter is taken (T the radial tool, U unflag).
    action: 'toggle_camera_preview',
    description: 'settings.keybinds.actions.toggle_camera_preview',
    defaultCombo: ['shift', 'Backslash'],
    section: 'view'
  },
  {
    // Lightroom's soft proofing (S there; S is the crop tool here).
    action: 'toggle_soft_proof',
    description: 'settings.keybinds.actions.toggle_soft_proof',
    defaultCombo: ['shift', 'KeyS'],
    section: 'view'
  },
  {
    action: 'toggle_mask_overlay',
    description: 'settings.keybinds.actions.toggle_mask_overlay',
    defaultCombo: ['KeyM'],
    section: 'view'
  },
  {
    action: 'toggle_mask_grayscale',
    description: 'settings.keybinds.actions.toggle_mask_grayscale',
    defaultCombo: ['alt', 'KeyM'],
    section: 'view'
  },
  {
    // Show only the selected layer (or component); neither Lightroom nor
    // Capture One has a solo (notes: parity-gaps/G29-layers.md, D1).
    action: 'toggle_layer_solo',
    description: 'settings.keybinds.actions.toggle_layer_solo',
    defaultCombo: ['KeyH'],
    section: 'view'
  },
  { action: 'rate_0', description: 'settings.keybinds.actions.rate_0', defaultCombo: ['Digit0'], section: 'rating' },
  { action: 'rate_1', description: 'settings.keybinds.actions.rate_1', defaultCombo: ['Digit1'], section: 'rating' },
  { action: 'rate_2', description: 'settings.keybinds.actions.rate_2', defaultCombo: ['Digit2'], section: 'rating' },
  { action: 'rate_3', description: 'settings.keybinds.actions.rate_3', defaultCombo: ['Digit3'], section: 'rating' },
  { action: 'rate_4', description: 'settings.keybinds.actions.rate_4', defaultCombo: ['Digit4'], section: 'rating' },
  { action: 'rate_5', description: 'settings.keybinds.actions.rate_5', defaultCombo: ['Digit5'], section: 'rating' },
  {
    action: 'color_label_none',
    description: 'settings.keybinds.actions.color_label_none',
    defaultCombo: ['shift', 'Digit0'],
    section: 'rating'
  },
  {
    action: 'color_label_red',
    description: 'settings.keybinds.actions.color_label_red',
    defaultCombo: ['Digit6'],
    aliasCombos: [['shift', 'Digit1']],
    section: 'rating'
  },
  {
    action: 'color_label_yellow',
    description: 'settings.keybinds.actions.color_label_yellow',
    defaultCombo: ['Digit7'],
    aliasCombos: [['shift', 'Digit2']],
    section: 'rating'
  },
  {
    action: 'color_label_green',
    description: 'settings.keybinds.actions.color_label_green',
    defaultCombo: ['Digit8'],
    aliasCombos: [['shift', 'Digit3']],
    section: 'rating'
  },
  {
    action: 'color_label_blue',
    description: 'settings.keybinds.actions.color_label_blue',
    defaultCombo: ['Digit9'],
    aliasCombos: [['shift', 'Digit4']],
    section: 'rating'
  },
  {
    action: 'color_label_purple',
    description: 'settings.keybinds.actions.color_label_purple',
    defaultCombo: ['shift', 'Digit5'],
    section: 'rating'
  },
  {
    action: 'toggle_adjustments',
    description: 'settings.keybinds.actions.toggle_adjustments',
    // D has always been taken by Develop before panel shortcuts run.
    defaultCombo: [],
    section: 'panels'
  },
  {
    action: 'toggle_masks',
    description: 'settings.keybinds.actions.toggle_masks',
    // M shows or hides the mask, as in Capture One.
    defaultCombo: ['shift', 'KeyM'],
    section: 'panels'
  },
  {
    action: 'toggle_metadata',
    description: 'settings.keybinds.actions.toggle_metadata',
    defaultCombo: ['KeyI'],
    section: 'panels'
  },
  {
    action: 'toggle_folder_tree',
    description: 'settings.keybinds.actions.toggle_folder_tree',
    defaultCombo: [],
    section: 'panels'
  },
  {
    action: 'toggle_analytics',
    description: 'settings.keybinds.actions.toggle_analytics',
    defaultCombo: ['KeyA'],
    section: 'panels'
  },
  {
    action: 'toggle_export',
    description: 'settings.keybinds.actions.toggle_export',
    // Lightroom's export; E is the eraser.
    defaultCombo: ['ctrl', 'shift', 'KeyE'],
    section: 'panels'
  },
  // Lightroom's Export with Previous: the last export's recipes and
  // settings for the selection, without the dialog.
  {
    action: 'export_previous',
    description: 'settings.keybinds.actions.export_previous',
    defaultCombo: ['ctrl', 'shift', 'alt', 'KeyE'],
    section: 'panels'
  },
  // Lightroom's panel keys; Tab and Shift+Tab act only while no field or
  // control has the focus (useKeyboardShortcuts). The earlier ⇧⌘B and ⌘B stay
  // as aliases.
  {
    action: 'toggle_side_panels',
    description: 'settings.keybinds.actions.toggle_side_panels',
    defaultCombo: ['Tab'],
    section: 'panels'
  },
  {
    action: 'toggle_all_panels',
    description: 'settings.keybinds.actions.toggle_all_panels',
    defaultCombo: ['shift', 'Tab'],
    section: 'panels'
  },
  {
    action: 'toggle_left_panel',
    description: 'settings.keybinds.actions.toggle_left_panel',
    defaultCombo: ['F7'],
    aliasCombos: [['ctrl', 'shift', 'KeyB']],
    section: 'panels'
  },
  {
    action: 'toggle_right_panel',
    description: 'settings.keybinds.actions.toggle_right_panel',
    defaultCombo: ['F8'],
    aliasCombos: [['ctrl', 'KeyB']],
    section: 'panels'
  },
  {
    // Lightroom's F6; ⌘J is Capture One's Move to Selects.
    action: 'toggle_bottom_panel',
    description: 'settings.keybinds.actions.toggle_bottom_panel',
    defaultCombo: ['F6'],
    section: 'panels'
  },
  // Lightroom's and Capture One's keys for these File/Edit/Photo menu
  // commands (src/utils/appMenu.ts); the code owning each registers it.
  {
    action: 'new_session',
    description: 'settings.keybinds.actions.new_session',
    defaultCombo: ['ctrl', 'KeyN'],
    section: 'library'
  },
  {
    action: 'open_session',
    description: 'settings.keybinds.actions.open_session',
    defaultCombo: ['ctrl', 'KeyO'],
    section: 'library'
  },
  {
    action: 'import_photos',
    description: 'settings.keybinds.actions.import_photos',
    defaultCombo: ['ctrl', 'shift', 'KeyI'],
    section: 'library'
  },
  {
    // Lightroom's Select None.
    action: 'select_none',
    description: 'settings.keybinds.actions.select_none',
    defaultCombo: ['ctrl', 'KeyD'],
    section: 'library'
  },
  {
    // Lightroom's Select Flagged Photos: every picked photograph of the
    // view. ⌥⌘A there; ⌘⌥A shows the activity centre here, so it starts
    // unbound and is assignable (Preferences).
    action: 'select_flagged',
    description: 'appMenu.items.select_flagged',
    defaultCombo: [],
    section: 'library'
  },
  {
    // Lightroom's Show in Finder.
    action: 'show_in_finder',
    description: 'settings.keybinds.actions.show_in_finder',
    defaultCombo: ['ctrl', 'KeyR'],
    section: 'library'
  },
  {
    action: 'open_settings',
    description: 'settings.keybinds.actions.open_settings',
    defaultCombo: ['ctrl', 'Comma'],
    section: 'library'
  },
  {
    action: 'focus_search',
    description: 'settings.keybinds.actions.focus_search',
    defaultCombo: ['ctrl', 'KeyF'],
    section: 'library'
  },
  {
    action: 'focus_keywords',
    description: 'settings.keybinds.actions.focus_keywords',
    defaultCombo: ['ctrl', 'KeyK'],
    section: 'library'
  },
  // Only while a camera is tethered.
  {
    action: 'tether_capture',
    description: 'settings.keybinds.actions.tether_capture',
    defaultCombo: ['ctrl', 'shift', 'KeyK'],
    section: 'library'
  },
  // Cursor tools take Capture One's keys (user decision, 2026-10-03), in
  // Develop only; Lightroom's K (brush) stays as an alias. R is Capture
  // One's straighten tool (2026-10-04; it was Lightroom's crop alias).
  {
    action: 'tool_select',
    description: 'settings.keybinds.actions.tool_select',
    defaultCombo: ['KeyV'],
    section: 'tools'
  },
  {
    action: 'tool_crop',
    description: 'settings.keybinds.actions.tool_crop',
    defaultCombo: ['KeyC'],
    section: 'tools'
  },
  {
    action: 'tool_straighten',
    description: 'settings.keybinds.actions.tool_straighten',
    defaultCombo: ['KeyR'],
    section: 'tools'
  },
  {
    // The crop tool's Auto; R is the straighten tool.
    action: 'auto_straighten',
    description: 'settings.keybinds.actions.auto_straighten',
    defaultCombo: ['shift', 'KeyR'],
    section: 'tools'
  },
  {
    action: 'tool_brush',
    description: 'settings.keybinds.actions.tool_brush',
    defaultCombo: ['KeyB'],
    aliasCombos: [['KeyK']],
    section: 'tools'
  },
  {
    action: 'tool_erase',
    description: 'settings.keybinds.actions.tool_erase',
    defaultCombo: ['KeyE'],
    section: 'tools'
  },
  {
    action: 'tool_linear',
    description: 'settings.keybinds.actions.tool_linear',
    defaultCombo: ['KeyL'],
    section: 'tools'
  },
  {
    action: 'tool_radial',
    description: 'settings.keybinds.actions.tool_radial',
    defaultCombo: ['KeyT'],
    section: 'tools'
  },
  {
    action: 'tool_spot',
    description: 'settings.keybinds.actions.tool_spot',
    // Lightroom's spot removal and Capture One's healing mask; Capture One's
    // spot removal key O as an alias.
    defaultCombo: ['KeyQ'],
    aliasCombos: [['KeyO']],
    section: 'tools'
  },
  // Lightroom's Refresh (`/`): the selected heal or clone spot gets another
  // automatic source, never the one it has nor one an earlier press turned
  // down (the spot list's button and the spot settings' item also do).
  {
    action: 'spot_new_source',
    description: 'settings.keybinds.actions.spot_new_source',
    defaultCombo: ['Slash'],
    section: 'tools'
  },
  {
    action: 'remove_objects',
    description: 'settings.keybinds.actions.remove_objects',
    // The spot removal tool's Remove with Detect objects: a click or box
    // selects an object and removes it (Shift with the tool's key).
    defaultCombo: ['shift', 'KeyQ'],
    section: 'tools'
  },
  // A new layer with the subject or the background selected, from the
  // keyboard (Capture One's keys; Lightroom has none for them).
  {
    action: 'mask_subject',
    description: 'settings.keybinds.actions.mask_subject',
    defaultCombo: ['shift', 'Comma'],
    section: 'tools'
  },
  {
    action: 'mask_background',
    description: 'settings.keybinds.actions.mask_background',
    defaultCombo: ['shift', 'Period'],
    section: 'tools'
  },
  {
    action: 'tool_wb',
    description: 'settings.keybinds.actions.tool_wb',
    defaultCombo: ['KeyW'],
    section: 'tools'
  },
  { action: 'undo', description: 'settings.keybinds.actions.undo', defaultCombo: ['ctrl', 'KeyZ'], section: 'editing' },
  {
    action: 'redo',
    description: 'settings.keybinds.actions.redo',
    defaultCombo: ['ctrl', 'KeyY'],
    aliasCombos: [['ctrl', 'shift', 'KeyZ']],
    section: 'editing'
  },
  {
    action: 'copy_adjustments',
    description: 'settings.keybinds.actions.copy_adjustments',
    defaultCombo: ['ctrl', 'shift', 'KeyC'],
    aliasCombos: [['ctrl', 'KeyC']],
    section: 'editing'
  },
  {
    action: 'paste_adjustments',
    description: 'settings.keybinds.actions.paste_adjustments',
    defaultCombo: ['ctrl', 'shift', 'KeyV'],
    aliasCombos: [['ctrl', 'KeyV']],
    section: 'editing'
  },
  {
    action: 'paste_from_previous',
    description: 'settings.keybinds.actions.paste_from_previous',
    // Lightroom's Previous.
    defaultCombo: ['ctrl', 'alt', 'KeyV'],
    section: 'editing'
  },
  {
    action: 'reset_adjustments',
    description: 'settings.keybinds.actions.reset_adjustments',
    // Lightroom's Reset: back to the photo's develop defaults.
    defaultCombo: ['ctrl', 'shift', 'KeyR'],
    section: 'editing'
  },
  {
    action: 'reset_to_neutral',
    description: 'settings.keybinds.actions.reset_to_neutral',
    defaultCombo: [],
    section: 'editing'
  },
  {
    action: 'sync_settings',
    description: 'settings.keybinds.actions.sync_settings',
    // Lightroom's Sync Settings.
    defaultCombo: ['ctrl', 'shift', 'KeyS'],
    section: 'editing'
  },
  {
    // Lightroom's New Snapshot: the current edit kept under a name of its
    // own (StudioSnapshots). ⌘N opens a session or catalog and ⇧⌘S syncs
    // the settings; ⇧⌘N is free in Lightroom and Capture One.
    action: 'new_snapshot',
    description: 'appMenu.items.new_snapshot',
    defaultCombo: ['ctrl', 'shift', 'KeyN'],
    section: 'editing'
  },
  {
    action: 'auto_adjust',
    description: 'settings.keybinds.actions.auto_adjust',
    // Capture One; Lightroom uses ⌘U.
    defaultCombo: ['ctrl', 'KeyL'],
    aliasCombos: [['ctrl', 'KeyU']],
    section: 'editing'
  },
  {
    action: 'auto_white_balance',
    description: 'settings.keybinds.actions.auto_white_balance',
    // Lightroom's.
    defaultCombo: ['ctrl', 'shift', 'KeyU'],
    section: 'editing'
  },
  {
    action: 'rotate_left',
    description: 'settings.keybinds.actions.rotate_left',
    defaultCombo: ['BracketLeft'],
    section: 'editing'
  },
  {
    action: 'rotate_right',
    description: 'settings.keybinds.actions.rotate_right',
    defaultCombo: ['BracketRight'],
    section: 'editing'
  },
  {
    action: 'toggle_crop',
    description: 'settings.keybinds.actions.toggle_crop',
    defaultCombo: ['KeyS'],
    section: 'editing'
  },
  {
    action: 'brush_size_up',
    description: 'settings.keybinds.actions.brush_size_up',
    defaultCombo: ['ctrl', 'ArrowUp'],
    section: 'editing'
  },
  {
    action: 'brush_size_down',
    description: 'settings.keybinds.actions.brush_size_down',
    defaultCombo: ['ctrl', 'ArrowDown'],
    section: 'editing'
  },
  // Slider Keys (SLK2, G53): hold the letter, then ↑ ↓ ← → or the wheel change
  // the slider; a tap keeps the letter's own action. They are no tap shortcuts
  // (`buildComboMap` leaves them out) and share letters with them by design.
  ...(
    [
      ['exposure', 'KeyQ', 'studio.develop.sliders.exposure'],
      ['contrast', 'KeyW', 'studio.develop.sliders.contrast'],
      ['brightness', 'KeyE', 'studio.develop.sliders.brightness'],
      ['saturation', 'KeyR', 'adjustments.color.saturation'],
      ['highlights', 'KeyA', 'studio.develop.sliders.highlights'],
      ['shadows', 'KeyS', 'studio.develop.sliders.shadows'],
      ['whites', 'KeyD', 'studio.develop.sliders.whites'],
      ['blacks', 'KeyF', 'studio.develop.sliders.blacks'],
      ['clarity', 'KeyZ', 'adjustments.details.clarity'],
      ['temperature', 'KeyT', 'adjustments.color.temperature'],
      // Assignable, free by default: X and the digits would reject or rate on
      // an aborted hold, and the other free letters are left to the user.
      ['tint', null, 'adjustments.color.tint'],
      ['vibrance', null, 'adjustments.color.vibrance'],
      ['structure', null, 'adjustments.details.structure'],
      ['dehaze', null, 'adjustments.details.dehaze']
    ] as const
  ).map(([name, code, description]): KeybindDefinition => ({
    action: `slider_${name}`,
    description,
    defaultCombo: code ? [code] : [],
    section: 'sliders'
  }))
];

/** Whether `action` is a Slider Key (a hold, not a tap shortcut). */
export function isSliderKeyAction(action: string): boolean {
  return action.startsWith('slider_');
}

/** Letters whose tap changes data (Pick, Unflag, Reject): a hold that is
 * aborted replays the tap, so a slider never sits on them. */
const SLIDER_KEY_RESERVED = new Set(['KeyP', 'KeyU', 'KeyX']);

/** Whether `combo` can start a hold: one plain letter, none of P U X (the
 * digits are no letters). Shift and Alt only ever step a hold already begun. */
export function validSliderKeyCombo(combo: string[]): boolean {
  return combo.length === 1 && /^Key[A-Z]$/.test(combo[0]) && !SLIDER_KEY_RESERVED.has(combo[0]);
}

/** Combo ("KeyQ") → the Slider Key action it holds, the user's own bindings
 * first. Two actions on one key (an edited settings file) leave the first. */
export function sliderKeyMap(keybinds?: Record<string, string[]> | null): Map<string, string> {
  const own = new Map<string, string>();
  const rest = new Map<string, string>();
  for (const def of KEYBIND_DEFINITIONS) {
    if (!isSliderKeyAction(def.action)) continue;
    const mine = keybinds?.[def.action]?.length;
    for (const combo of effectiveCombos(def, keybinds)) {
      if (!validSliderKeyCombo(combo)) continue;
      const target = mine ? own : rest;
      if (!target.has(combo[0])) target.set(combo[0], def.action);
    }
  }
  return new Map([...rest, ...own]);
}

/** The keycap text of the key that holds Slider Key `name` ("exposure"), or
 * null when it has none. */
export function sliderKeyLabel(
  name: string,
  keybinds: Record<string, string[]> | null | undefined,
  osPlatform: string,
  language = 'en'
): string | null {
  const def = KEYBIND_DEFINITIONS.find((d) => d.action === `slider_${name}`);
  const combo = def && effectiveCombos(def, keybinds).find(validSliderKeyCombo);
  return combo ? formatCombo(combo, osPlatform, language) : null;
}

/** Combos that trigger an action: the user's own, else the default and its
 * aliases. An empty user combo disables the action. */
/** The keys a focused slider moves itself with. */
const RANGE_KEYS = new Set(['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown', 'Home', 'End', 'PageUp', 'PageDown']);

const TEXT_INPUT_TYPES = new Set([
  'text',
  'search',
  'url',
  'tel',
  'email',
  'password',
  'number',
  'date',
  'datetime-local',
  'month',
  'time',
  'week'
]);

/**
 * Whether the focused `target` keeps the key `code` for itself. A text
 * field, select or editable text keeps every key. A focused slider keeps
 * only the keys that move it, so M, F, ratings and tool keys still work.
 * A checkbox keeps Space for toggling. A select has no text to edit, so
 * ⌘/Ctrl combos (⌘Z undo, ⇧⌘Z redo) pass through to the app: the select
 * keeps the focus after a choice (Base curve) and would swallow the undo.
 */
export function fieldOwnsKey(target: EventTarget | null, code: string, command = false): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target instanceof HTMLInputElement && target.type === 'range') return RANGE_KEYS.has(code);
  if (target instanceof HTMLInputElement && target.type === 'checkbox') return !command && code === 'Space';
  if (
    command &&
    (target.closest('select') || (target instanceof HTMLInputElement && !TEXT_INPUT_TYPES.has(target.type)))
  )
    return false;
  return Boolean(target.closest('input,textarea,select,[contenteditable="true"]'));
}

export function effectiveCombos(def: KeybindDefinition, keybinds?: Record<string, string[]> | null): string[][] {
  const userCombo = keybinds?.[def.action];
  if (userCombo !== undefined) return userCombo.length > 0 ? [userCombo] : [];
  return [def.defaultCombo, ...(def.aliasCombos ?? [])].filter((combo) => combo.length > 0);
}

/** Combo string ("ctrl+shift+KeyC") → actions bound to it: first the ones
 * the user bound to that key, then the rest, each group in the table's
 * order; actions scoped to different views may share a key. The first
 * action that can act runs, so a key the user assigned keeps working when a
 * later version gives the same key to a new action's default, and two
 * bindings of the user's keep their order (CX14's follow-up, G53). */
export function buildComboMap(keybinds?: Record<string, string[]> | null): Map<string, string[]> {
  const groups = new Map<string, { own: string[]; rest: string[] }>();
  for (const def of KEYBIND_DEFINITIONS) {
    // Slider Keys are holds, handled by useQuickAdjust, not tap shortcuts.
    if (isSliderKeyAction(def.action)) continue;
    const own = keybinds?.[def.action];
    for (const combo of effectiveCombos(def, keybinds)) {
      const key = combo.join('+');
      const group = groups.get(key) ?? { own: [], rest: [] };
      (own?.length ? group.own : group.rest).push(def.action);
      groups.set(key, group);
    }
  }
  return new Map([...groups].map(([key, group]) => [key, [...group.own, ...group.rest]]));
}

/** Actions that share a key with another action; the shortcut editor marks them. */
/** Default keys a Library-only and a Develop-only action share (E: loupe /
 * eraser; S: collapse or expand a stack / crop; ⇧S: move to the stack's
 * top / soft proofing). */
const VIEW_SPLIT_KEYS = [
  ['view_loupe', 'tool_erase'],
  ['stack_toggle', 'toggle_crop'],
  ['stack_move_top', 'toggle_soft_proof']
];

/** Whether `actions`, bound to one key, belong to different views. */
export function splitByView(actions: string[]): boolean {
  return actions.length === 2 && VIEW_SPLIT_KEYS.some((pair) => pair.every((a) => actions.includes(a)));
}

export function conflictingActions(keybinds?: Record<string, string[]> | null): Set<string> {
  const actions = new Set<string>();
  for (const bound of buildComboMap(keybinds).values()) {
    if (bound.length > 1 && !splitByView(bound)) {
      bound.forEach((action) => actions.add(action));
    }
  }
  // Slider Keys only conflict among themselves: a letter may be a slider and a
  // tool at once (tap or hold), but not two sliders.
  const sliderKeys = new Map<string, string[]>();
  for (const def of KEYBIND_DEFINITIONS) {
    if (!isSliderKeyAction(def.action)) continue;
    for (const combo of effectiveCombos(def, keybinds)) {
      sliderKeys.set(combo.join('+'), [...(sliderKeys.get(combo.join('+')) ?? []), def.action]);
    }
  }
  for (const bound of sliderKeys.values()) if (bound.length > 1) bound.forEach((action) => actions.add(action));
  return actions;
}

const symMap: Record<string, string> = {
  Space: 'Space',
  Backspace: '⌫',
  Enter: 'Enter',
  Delete: 'Delete',
  ArrowUp: '↑',
  ArrowDown: '↓',
  ArrowLeft: '←',
  ArrowRight: '→',
  BracketLeft: '[',
  BracketRight: ']',
  Minus: '-',
  Equal: '+',
  Comma: ',',
  Period: '.',
  Slash: '/',
  Semicolon: ';',
  Quote: "'",
  Backquote: '`',
  Backslash: '\\',
  Tab: 'Tab',
  Escape: 'Esc',
  PageUp: 'Page Up',
  PageDown: 'Page Down',
  Home: 'Home',
  End: 'End',
  Insert: 'Insert',
  NumpadAdd: 'Numpad +',
  NumpadMultiply: 'Numpad *',
  NumpadDivide: 'Numpad /',
  NumpadSubtract: 'Numpad -',
  NumpadDecimal: 'Numpad .',
  NumpadComma: 'Numpad ,',
  NumpadEnter: 'Numpad Enter',
  NumpadEqual: 'Numpad =',
  CapsLock: 'Caps Lock',
  PrintScreen: 'PrtSc'
};

/** Keys named the same on every layout (`KeyboardEvent.key` = `code`). */
const NAMED_KEYS = new Set([
  'ArrowLeft',
  'ArrowRight',
  'ArrowUp',
  'ArrowDown',
  'Home',
  'End',
  'PageUp',
  'PageDown',
  'Delete',
  'Backspace',
  'Insert',
  'Escape',
  'Enter',
  'Tab'
]);
/** Characters whose key has one name in the shortcut table. */
const CHARACTER_CODES: Record<string, string> = { ' ': 'Space', ',': 'Comma', '[': 'BracketLeft', ']': 'BracketRight' };

/**
 * The physical key of `event`, as `KeyboardEvent.code` names it. A key press
 * injected as a character (Windows SendInput without a scan code or as
 * Unicode: on-screen keyboards, remote desktop, AutoHotkey, test drivers)
 * arrives without its code: then the key it typed stands for it where that
 * names one key — digits, letters, the named keys (arrows, Home/End, Delete,
 * Escape…), F-keys, space, comma and brackets. Without that the rating keys
 * 1–5 did nothing while P and X (matched by letter) worked (RATE2).
 */
export function eventCode(event: Pick<KeyboardEvent, 'code' | 'key'>): string {
  if (event.code && event.code !== 'Unidentified') return event.code;
  const key = event.key ?? '';
  if (/^[0-9]$/.test(key)) return `Digit${key}`;
  if (/^[a-zA-Z]$/.test(key)) return `Key${key.toUpperCase()}`;
  if (NAMED_KEYS.has(key) || /^F([1-9]|1[0-9]|2[0-4])$/.test(key)) return key;
  return CHARACTER_CODES[key] ?? '';
}

export function normalizeCombo(event: KeyboardEvent, osPlatform?: string, libraryPlainDelete = false): string[] {
  const physical = eventCode(event);
  const isMacDelete =
    osPlatform === 'macos' && physical === 'Backspace' && (event.ctrlKey || event.metaKey || libraryPlainDelete);
  const parts: string[] = [];
  if ((event.ctrlKey || event.metaKey) && !isMacDelete) parts.push('ctrl');
  if (event.shiftKey) parts.push('shift');
  if (event.altKey) parts.push('alt');
  let code = isMacDelete ? 'Delete' : physical;
  if (event.key && /^[a-zA-Z]$/.test(event.key)) {
    code = `Key${event.key.toUpperCase()}`;
  } else if (event.altKey && /^Key[A-Z]$/.test(code) && event.keyCode >= 65 && event.keyCode <= 90) {
    // ⌥ (macOS) turns the letter into another character (⌥Y types ¥ or Ω):
    // the letter the key types without it, as the webview reports it in
    // keyCode, not its place (Y and Z swap on German and Swiss keyboards).
    code = `Key${String.fromCharCode(event.keyCode)}`;
  } else if ((event.ctrlKey || event.metaKey) && (event.key === '+' || event.key === '-')) {
    // ⌘+ and ⌘- zoom by the character on every layout (German: + and - have
    // keys of their own; US: ⌘+ is ⌘⇧=), as in every photo editor.
    code = event.key === '+' ? 'Equal' : 'Minus';
    const shift = parts.indexOf('shift');
    if (shift >= 0) parts.splice(shift, 1);
  } else if (/^Numpad[0-9]$/.test(code)) {
    code = `Digit${code.slice(-1)}`;
  } else if (code === 'NumpadAdd') {
    code = 'Equal';
  } else if (code === 'NumpadSubtract') {
    code = 'Minus';
  } else if (event.key === '/' && /^(Digit[0-9]|Quote|Minus|Equal|Backslash|Intl.*)$/.test(code)) {
    // The slash typed with Shift (German Shift+7) or elsewhere on the
    // layout: the key it produces, without the Shift that made it.
    code = 'Slash';
    const shift = parts.indexOf('shift');
    if (shift >= 0) parts.splice(shift, 1);
  }
  if (isValidShortcutKey(code)) {
    parts.push(code);
  }
  return parts;
}

/** Punctuation keys: matched by place, named by what they type. */
const PLACE_KEYS = new Set([
  'Backquote',
  'Minus',
  'Equal',
  'BracketLeft',
  'BracketRight',
  'Backslash',
  'Semicolon',
  'Quote',
  'Comma',
  'Period'
]);

/** Whether a combo's Equal or Minus stands for the + or - character (comboKeyChar's `withCtrl`):
 * only with ⌘/Ctrl and without Shift, as normalizeCombo drops the Shift of a ⌘+ / ⌘- press. A
 * recorded ⌘/Ctrl+Shift binding there is the physical key (de-CH Ctrl+Shift+' stays "'"). */
export function ctrlCharCombo(combo: string[]): boolean {
  return combo.includes('ctrl') && !combo.includes('shift');
}

/** The character a key stands for in a combo on the active layout: what a
 * punctuation key types there ("ä" for Quote on a German keyboard). With
 * ⌘/Ctrl, Equal and Minus are + and - on every layout: normalizeCombo
 * matches ⌘+ and ⌘- by the character (⌘⇧= on a US keyboard, ⌘⇧1 on a Swiss
 * one), as Safari's and the photo editors' menus show them. Null for keys
 * that are not punctuation. */
export function comboKeyChar(code: string, withCtrl = false): string | null {
  if (!PLACE_KEYS.has(code)) return code === 'Slash' ? '/' : null;
  if (withCtrl && code === 'Equal') return '+';
  if (withCtrl && code === 'Minus') return '-';
  return layoutChars().get(code) ?? symMap[code] ?? null;
}

/** A key's label is what its keycap shows on the active layout, dead keys included: the Swiss
 * German key at the US "]" place reads "¨", the German one "+", the US one "]" (ROT1). Shortcuts
 * are bound by place, so a US name for a dead key would point to a key the user cannot find on
 * the keyboard, and would pair "Ü" with "]" for Rotate Left/Right. */
function codeToDisplayLabel(code: string, withCtrl = false): string | null {
  if (/^Key[A-Z]$/.test(code) || /^Digit[0-9]$/.test(code)) {
    return code[code.length - 1].toUpperCase();
  }
  if (/^Numpad[0-9]$/.test(code)) {
    return `Numpad ${code.slice(-1)}`;
  }
  const char = comboKeyChar(code, withCtrl);
  if (char !== null) return char.toLocaleUpperCase();
  return symMap[code] ?? null;
}

function isValidShortcutKey(code: string): boolean {
  if (code.startsWith('Key') || code.startsWith('Digit')) return true;
  if (code.startsWith('F') && /^\d+$/.test(code.slice(1))) return true;
  if (/^Numpad[0-9]$/.test(code)) return true;
  return code in symMap;
}

/** What the keycaps of a national keyboard say where it differs from the English names (a keyboard
 * sold in Germany prints Entf, Leertaste, Pos1); a key not listed keeps its name. */
const KEY_NAMES: Record<string, Record<string, string>> = {
  de: {
    Space: 'Leertaste',
    Delete: 'Entf',
    Home: 'Pos1',
    End: 'Ende',
    PageUp: 'Bild ↑',
    PageDown: 'Bild ↓',
    Insert: 'Einfg'
  },
  fr: { Space: 'Espace', Delete: 'Suppr', Home: 'Début', End: 'Fin', PageUp: 'Page préc.', PageDown: 'Page suiv.' },
  es: { Space: 'Espacio', Delete: 'Supr', Home: 'Inicio', End: 'Fin', PageUp: 'Re Pág', PageDown: 'Av Pág' },
  it: { Space: 'Spazio', Delete: 'Canc', End: 'Fine', PageUp: 'Pag ↑', PageDown: 'Pag ↓' },
  ca: { Space: 'Espai', Delete: 'Supr', Home: 'Inici', End: 'Fi', PageUp: 'Re Pàg', PageDown: 'Av Pàg' },
  pt: { Space: 'Espaço' },
  pl: { Space: 'Spacja' },
  ru: { Space: 'Пробел' },
  ja: { Space: 'スペース' },
  ko: { Space: '스페이스' },
  'zh-CN': { Space: '空格' },
  'zh-TW': { Space: '空白鍵' }
};

export function formatKeyCode(key: string, osPlatform: string, withCtrl = false, language = 'en'): string {
  const german = language.split('-')[0] === 'de';
  if (key === 'ctrl') return osPlatform === 'macos' ? '⌘' : german ? 'Strg' : 'Ctrl';
  if (key === 'shift') return german && osPlatform !== 'macos' ? 'Umschalt' : 'Shift';
  if (key === 'alt') return osPlatform === 'macos' ? '⌥' : 'Alt';
  if (key === 'Delete' && osPlatform === 'macos') return '⌫ / Delete / ⌘+⌫';
  const names = KEY_NAMES[language] ?? KEY_NAMES[language.split('-')[0]];
  if (names?.[key] && osPlatform !== 'macos') return names[key];
  const label = codeToDisplayLabel(key, withCtrl);
  return label || key;
}

/** macOS names keys with glyphs, in Apple's order (⌃⌥⇧⌘). */
const MAC_MODIFIERS: [string, string][] = [
  ['alt', '⌥'],
  ['shift', '⇧'],
  ['ctrl', '⌘']
];
const MAC_KEYS: Record<string, string> = { Delete: '⌫', Backspace: '⌫' };

/** A combo as menus and Preferences show it: "⇧⌘G" on macOS (the system's
 * notation), "Ctrl+Shift+G" elsewhere; punctuation as the active keyboard
 * layout types it. */
export function formatCombo(combo: string[], osPlatform: string, language = 'en'): string {
  const key = combo[combo.length - 1];
  const withCtrl = ctrlCharCombo(combo);
  if (osPlatform === 'macos') {
    const modifiers = MAC_MODIFIERS.filter(([part]) => combo.includes(part))
      .map(([, glyph]) => glyph)
      .join('');
    return modifiers + (MAC_KEYS[key] ?? formatKeyCode(key, osPlatform, withCtrl, language));
  }
  return combo.map((part) => formatKeyCode(part, osPlatform, withCtrl, language)).join('+');
}

/** Each key of a combo named on its own, as the Preferences shortcut list shows them ("Ctrl", "+"):
 * the key is named in the combo's context, so ⌘/Ctrl with Equal reads "+" there as in the menus. */
export function comboKeyLabels(combo: string[], osPlatform: string, language = 'en'): string[] {
  const withCtrl = ctrlCharCombo(combo);
  return combo.map((part) => formatKeyCode(part, osPlatform, withCtrl, language));
}

/** The first key of an action for tooltips ("B", "Ctrl+Shift+E", "⇧⌘E"),
 * or null when it has none. */
export function shortcutHint(
  action: string,
  keybinds: Record<string, string[]> | null | undefined,
  osPlatform: string,
  language = 'en'
): string | null {
  const def = KEYBIND_DEFINITIONS.find((d) => d.action === action);
  const combo = def && effectiveCombos(def, keybinds)[0];
  return combo ? formatCombo(combo, osPlatform, language) : null;
}
