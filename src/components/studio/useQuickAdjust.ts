import { useEffect, useRef, useState } from 'react';
import i18n from 'i18next';
import { debouncedSetHistory, useEditorStore } from '../../store/useEditorStore';
import { settingsSavesSettled, useSettingsStore } from '../../store/useSettingsStore';
import { useUIStore } from '../../store/useUIStore';
import { useEditorActions } from '../../hooks/useEditorActions';
import { Panel } from '../ui/AppProperties';
import { INITIAL_ADJUSTMENTS, type Adjustments } from '../../utils/adjustments';
import { eventCode, normalizeCombo, sliderKeyMap } from '../../utils/keyboardUtils';
import { swallowNextClick } from '../../utils/swallowClick';
import { draftFor, flushSliderDraft } from '../../utils/sliderDraft';
import { fetchAsShot } from '../../utils/whiteBalance';
import { stepOf } from './sliderFeel';
import {
  kelvinKey,
  kelvinTargetFor,
  markAltUsed,
  setKelvinTarget,
  setSliderKeyHeld,
  showSliderKey
} from './sliderKeyState';
import {
  createWheelSteps,
  dragMoved,
  dragStart,
  dragValue,
  photoDefaultsFor,
  sliderKeySpec,
  sliderTarget,
  steppedValue,
  type SliderKeySpec,
  type SliderTarget
} from './sliderKeys';

/** Marks the key event replayed after a plain tap, so it reaches the key's
 * usual action (a tool, full screen, …). */
const REPLAYED = Symbol('slider-key-replay');

/** A hold shown for this long lights up its row though nothing moved yet. */
const SHOW_AFTER_MS = 200;
/** A letter held this long may be auto-repeating: Linux X11 without detectable
 * auto-repeat sends a key up and down in a row for it. */
const REPEAT_AFTER_MS = 250;
/** How soon a key down after the key up still counts as the same hold. */
const REPEAT_GAP_MS = 30;

const MODIFIER_KEYS = new Set(['Shift', 'Alt', 'AltGraph', 'Control', 'Meta', 'OS', 'CapsLock']);

export interface QuickAdjustReadout {
  label: string;
  value: number;
  unit: string;
  /** Shift (coarse) or Alt (fine) steps shown beside the value. */
  mode: 'coarse' | 'fine' | null;
  x: number;
  y: number;
}

interface Held {
  spec: SliderKeySpec;
  /** The physical key (`KeyboardEvent.code`): its key up ends the hold,
   * whatever character Option or a layout makes of it. */
  physical: string;
  event: KeyboardEvent;
  startedAt: number;
  /** An arrow, the wheel, a drag or Space was used: no tap to replay. */
  used: boolean;
  /** A value changed: the hold is one History step (`isSliderDragging`). */
  changed: boolean;
  release: ReturnType<typeof setTimeout> | null;
  show: ReturnType<typeof setTimeout> | null;
  /** The recipe before the first change, to tell a hold that ended where it began. */
  before: string | null;
  /** What the slider held before the first change: its value and the recipe
   * keys it writes. */
  start: { value: number; patch: Record<string, unknown> } | null;
  /** Steps pressed before the Kelvin balance arrived; applied when it does. */
  endAfterRead: boolean;
  waiting: Array<{
    compute: (target: SliderTarget, current: number, defaults: Adjustments) => number;
    event?: { shiftKey: boolean; altKey: boolean };
  }>;
  /** The wheel's pixels of this hold only. */
  wheel: ReturnType<typeof createWheelSteps>;
}

function inViewer(target: EventTarget | null) {
  return target instanceof Element && Boolean(target.closest('.studio-viewer'));
}

/**
 * Slider Keys, one tool (SLK2, G53; notes: reference/slk1-2026-12-04-decision.md):
 * hold a letter (Capture One's Quick Adjust keys) and ↑ → / ↓ ← or the wheel
 * step the slider, a drag over the photo moves it, Space resets it. Shift is
 * coarse and Alt fine, the steps are the slider's own key steps. A tap keeps
 * the letter's own action. Active in Develop; returns the readout to show
 * beside the pointer.
 */
export function useQuickAdjust(active: boolean) {
  const { setAdjustments } = useEditorActions();
  const setRef = useRef(setAdjustments);
  setRef.current = setAdjustments;
  const [readout, setReadout] = useState<QuickAdjustReadout | null>(null);

  useEffect(() => {
    if (!active) return;
    let held: Held | null = null;
    let pointer: { x: number; y: number } | null = null;
    let drag: { x: number; raw?: number } | null = null;
    /** What the readout shows, to update its Shift/Alt mode when they change. */
    let shownNow: { target: SliderTarget; value: number } | null = null;
    // Alt was pressed during a hold: its key up is no tap on the menu bar.
    let altGuard = false;

    const kelvinKeyNow = (values: Adjustments) => {
      const { appSettings } = useSettingsStore.getState();
      return kelvinKey(
        values,
        appSettings?.tonemapperOverrideEnabled ? (appSettings.defaultRawTonemapper ?? 'agx') : null
      );
    };
    /** Rebases a drag on the value an arrow, the wheel or Space set. */
    const rebased =
      (compute: (target: SliderTarget, current: number, defaults: Adjustments) => number) =>
      (target: SliderTarget, current: number, defaults: Adjustments) => {
        if (drag) drag.raw = undefined;
        return compute(target, current, defaults);
      };

    const context = () => {
      const editor = useEditorStore.getState();
      const image = editor.selectedImage;
      if (!image?.isReady) return null;
      // Steps within a commit interval build on the drag's uncommitted draft.
      const adjustments = draftFor(image.path) || editor.adjustments;
      const layer =
        useUIStore.getState().activePanel === Panel.Masks
          ? adjustments.masks.find((m) => m.id === editor.activeMaskContainerId)
          : undefined;
      // The Kelvin balance moves while the white balance tool shows it. A RAW
      // whose tool has not read its balance yet is left alone.
      const kelvin = layer || !image.isRaw ? null : kelvinTargetFor(image.path, kelvinKeyNow(adjustments));
      const spec = held!.spec;
      if (kelvin === undefined && (spec.name === 'temperature' || spec.name === 'tint')) return 'unread' as const;
      return { editor, image, adjustments, layer, target: sliderTarget(spec, kelvin ?? null) };
    };
    const place = () => {
      if (pointer) return pointer;
      const box = document.querySelector('.studio-viewer')?.getBoundingClientRect();
      return box
        ? { x: box.left + box.width / 2, y: box.top + box.height / 2 }
        : { x: window.innerWidth / 2, y: window.innerHeight / 2 };
    };
    const show = (target: SliderTarget, value: number, event?: { shiftKey: boolean; altKey: boolean }) => {
      shownNow = { target, value };
      const where = place();
      setReadout({
        label: i18n.t(target.spec.label),
        value,
        unit: target.unit,
        mode: event?.altKey ? 'fine' : event?.shiftKey ? 'coarse' : null,
        x: where.x,
        y: where.y
      });
    };
    /** Changes the held slider to what `compute` makes of its value. */
    const change = (
      compute: (target: SliderTarget, current: number, defaults: Adjustments) => number,
      event?: { shiftKey: boolean; altKey: boolean }
    ) => {
      if (!held) return;
      held.used = true;
      showSliderKey(held.spec.name);
      const ctx = context();
      if (ctx === 'unread') {
        held.waiting.push({ compute, event });
        return;
      }
      if (!ctx) return;
      const { editor, image, adjustments, layer, target } = ctx;
      const values = (layer?.adjustments ?? adjustments) as Adjustments;
      const current = target.read(values);
      const defaults = layer ? INITIAL_ADJUSTMENTS : photoDefaultsFor(image, adjustments.toneVersion ?? 1);
      const next = compute(target, current, defaults);
      if (event?.altKey) altGuard = true;
      if (next !== current) {
        held.before ??= JSON.stringify(draftFor(image.path) || editor.adjustments);
        held.start ??= {
          value: current,
          patch: Object.fromEntries(
            target.fields.map((key) => [key, (values as unknown as Record<string, unknown>)[key]])
          )
        };
        const start = held.start;
        // Back at the start value: the recipe as it was, not "Custom" white balance.
        const write = (v: Adjustments): Adjustments =>
          next === start.value ? ({ ...v, ...start.patch } as Adjustments) : target.write(v, next);
        held.changed = true;
        if (!editor.isSliderDragging) editor.setEditor({ isSliderDragging: true });
        setRef.current((prev) =>
          layer
            ? {
                ...prev,
                masks: prev.masks.map((m) =>
                  m.id === layer.id ? { ...m, adjustments: write(m.adjustments as Adjustments) } : m
                )
              }
            : write(prev)
        );
      }
      show(target, next, event);
    };
    const finish = () => {
      if (held) {
        if (held.release) clearTimeout(held.release);
        if (held.show) clearTimeout(held.show);
        if (held.changed) {
          const editor = useEditorStore.getState();
          // A drag's draft commits first, so the hold ends on what it made.
          flushSliderDraft();
          const returned = held.before === JSON.stringify(useEditorStore.getState().adjustments);
          editor.setEditor({ isSliderDragging: false });
          // Up and back down to where it began is no step: it would also
          // cut off the Redo list.
          if (returned) debouncedSetHistory.cancel();
        }
      }
      held = null;
      drag = null;
      shownNow = null;
      setSliderKeyHeld(false);
      showSliderKey(null);
      setReadout(null);
    };
    /** Ends the hold; a tap that moved nothing still does what the key did. */
    const end = (replay: boolean) => {
      // Steps still waiting for the Kelvin balance are applied before it ends.
      if (replay && held?.waiting.length) {
        held.endAfterRead = true;
        return;
      }
      const done = held;
      finish();
      if (!done || done.used || !replay) return;
      const { event } = done;
      const again = new KeyboardEvent('keydown', {
        key: event.key,
        code: event.code,
        bubbles: true,
        cancelable: true
      });
      (again as KeyboardEvent & { [REPLAYED]?: boolean })[REPLAYED] = true;
      (event.target instanceof EventTarget ? event.target : window).dispatchEvent(again);
    };
    /** Shift or Alt came or went: the readout names the step the next one takes. */
    const modifiers = (e: KeyboardEvent) => {
      if (held && shownNow && (e.key === 'Shift' || e.key === 'Alt'))
        show(shownNow.target, shownNow.value, { shiftKey: e.shiftKey, altKey: e.altKey });
    };
    /** The Kelvin balance of the photo is read again for T and Tint: the white
     * balance tool reads it only while its tab shows. */
    const readKelvin = (spec: SliderKeySpec) => {
      const { selectedImage: image, adjustments } = useEditorStore.getState();
      if ((spec.name !== 'temperature' && spec.name !== 'tint') || !image?.isRaw) return;
      const path = image.path;
      const mine = held;
      const key = kelvinKeyNow(adjustments);
      void settingsSavesSettled()
        .then(() => fetchAsShot(path, adjustments))
        .then((balance) => {
          setKelvinTarget(path, key, balance);
          // Presses that came before the balance: now they can act.
          const waiting = held && held === mine ? held.waiting.splice(0) : [];
          for (const step of waiting) change(step.compute, step.event);
        })
        .catch(() => undefined)
        .then(() => {
          if (!held || held !== mine) return;
          mine.waiting = [];
          // A key let go while the balance was read ends the hold now.
          if (mine.endAfterRead) end(true);
        });
    };
    const swallow = (e: Event) => {
      e.preventDefault();
      e.stopImmediatePropagation();
    };

    const onKeyDown = (e: KeyboardEvent) => {
      if ((e as KeyboardEvent & { [REPLAYED]?: boolean })[REPLAYED]) return;
      if (held) {
        if (e.key === 'Control' || e.key === 'Meta' || e.ctrlKey || e.metaKey) {
          // A command starts: macOS drops the letter's key up after ⌘.
          end(false);
          return;
        }
        if (e.key === 'Alt') {
          // Alt steps finer; it neither opens the menu bar (Windows) nor, with
          // an arrow, goes back (Alt+←).
          altGuard = true;
          markAltUsed();
          modifiers(e);
          return;
        }
        if (MODIFIER_KEYS.has(e.key) || e.key === 'Escape') return modifiers(e);
        swallow(e);
        const code = eventCode(e);
        if (code === held.physical) {
          // Auto-repeat of the letter, or the repeat's key up and down on X11.
          if (held.release) {
            clearTimeout(held.release);
            held.release = null;
          }
          return;
        }
        const arrow = ({ ArrowUp: 1, ArrowRight: 1, ArrowDown: -1, ArrowLeft: -1 } as Record<string, 1 | -1>)[code];
        if (arrow) {
          change(
            rebased((target, current) => {
              const delta = stepOf(target.keys.slider, e.shiftKey, e.altKey);
              return steppedValue(target, current, arrow * delta, Math.min(target.spec.step, delta));
            }),
            e
          );
        } else if (code === 'Space' && !e.repeat) {
          change(
            rebased((target, _current, defaults) => steppedValue(target, target.reset(defaults), 0)),
            e
          );
        }
        return;
      }
      const settings = useSettingsStore.getState();
      const combo = normalizeCombo(e, settings.osPlatform);
      // Only the plain letter starts a hold: ⇧Q is Remove Objects, ⌘Q quits.
      const action = combo.length === 1 && !e.repeat ? sliderKeyMap(settings.appSettings?.keybinds).get(combo[0]) : '';
      const spec = action && sliderKeySpec(action);
      if (
        !spec ||
        document.querySelector('dialog[open],[aria-modal="true"]') ||
        !useEditorStore.getState().selectedImage?.isReady
      )
        return;
      // A focused slider takes the letter too (Tab brought the focus there);
      // text fields keep every key.
      const field =
        e.target instanceof HTMLElement ? e.target.closest('input,textarea,select,[contenteditable="true"]') : null;
      if (field && !(field instanceof HTMLInputElement && field.type === 'range')) return;
      // Defer the key: a tap still does what the key did before.
      swallow(e);
      held = {
        spec,
        physical: eventCode(e),
        event: e,
        startedAt: performance.now(),
        used: false,
        changed: false,
        before: null,
        start: null,
        waiting: [],
        endAfterRead: false,
        wheel: createWheelSteps(),
        release: null,
        show: setTimeout(() => showSliderKey(spec.name), SHOW_AFTER_MS)
      };
      setSliderKeyHeld(true);
      readKelvin(spec);
    };
    const onKeyUp = (e: KeyboardEvent) => {
      if (e.key === 'Alt' && altGuard) {
        altGuard = false;
        e.preventDefault();
        modifiers(e);
        return;
      }
      if (e.key === 'Shift') modifiers(e);
      if (!held || eventCode(e) !== held.physical) return;
      if (held.release) return;
      if (performance.now() - held.startedAt < REPEAT_AFTER_MS) return end(true);
      held.release = setTimeout(() => end(true), REPEAT_GAP_MS);
    };
    const onBlur = () => {
      altGuard = false;
      end(false);
    };
    const onHidden = () => {
      if (document.hidden) end(false);
    };
    const onWheel = (e: WheelEvent) => {
      if (!held) return;
      swallow(e);
      pointer = { x: e.clientX, y: e.clientY };
      if (e.altKey) altGuard = true;
      const steps = held.wheel(e);
      if (!steps) {
        held.used = true;
        return;
      }
      change(
        rebased((target, current) => {
          const delta = stepOf(target.keys.slider, e.shiftKey, e.altKey);
          return steppedValue(target, current, steps * delta, Math.min(target.spec.step, delta));
        }),
        e
      );
    };
    const onPointerDown = (e: PointerEvent) => {
      if (!held || e.button !== 0 || !inViewer(e.target)) return;
      swallow(e);
      swallowNextClick();
      drag = { x: e.clientX };
      pointer = { x: e.clientX, y: e.clientY };
    };
    const onPointerMove = (e: PointerEvent) => {
      pointer = { x: e.clientX, y: e.clientY };
      if (!held || !drag) return;
      swallow(e);
      const dx = e.clientX - drag.x;
      if (dx === 0) return;
      drag.x = e.clientX;
      const moving = drag;
      change((target, current) => {
        moving.raw = dragMoved(target, moving.raw ?? dragStart(target, current), dx, e.altKey);
        return dragValue(target, moving.raw, e.altKey);
      }, e);
    };
    const onPointerUp = (e: PointerEvent) => {
      if (!drag) return;
      swallow(e);
      drag = null;
    };

    window.addEventListener('keydown', onKeyDown, true);
    window.addEventListener('keyup', onKeyUp, true);
    window.addEventListener('blur', onBlur);
    document.addEventListener('visibilitychange', onHidden);
    window.addEventListener('wheel', onWheel, { capture: true, passive: false });
    window.addEventListener('pointerdown', onPointerDown, true);
    window.addEventListener('pointermove', onPointerMove, true);
    window.addEventListener('pointerup', onPointerUp, true);
    return () => {
      finish();
      window.removeEventListener('keydown', onKeyDown, true);
      window.removeEventListener('keyup', onKeyUp, true);
      window.removeEventListener('blur', onBlur);
      document.removeEventListener('visibilitychange', onHidden);
      window.removeEventListener('wheel', onWheel, true);
      window.removeEventListener('pointerdown', onPointerDown, true);
      window.removeEventListener('pointermove', onPointerMove, true);
      window.removeEventListener('pointerup', onPointerUp, true);
    };
  }, [active]);

  return readout;
}
