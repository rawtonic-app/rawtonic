import { useSyncExternalStore } from 'react';
import type { Balance } from '../../utils/whiteBalance';

/**
 * What Slider Keys (useQuickAdjust.ts) share with the panel: whether a letter
 * is held (the sliders' hover arrows then keep still), which row lights up,
 * and the Kelvin balance the white balance tool read for the photo.
 */

let holding = false;
let shown: string | null = null;
const listeners = new Set<() => void>();
const notify = () => listeners.forEach((listener) => listener());
const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};

/** A Slider Key letter is held: hovered sliders do not also take the arrows. */
export const sliderKeyHeld = () => holding;
export function setSliderKeyHeld(next: boolean) {
  holding = next;
}

/** The row of the held slider ("exposure") lights up; null for none. */
export function showSliderKey(name: string | null) {
  if (shown === name) return;
  shown = name;
  notify();
}

/** Whether `name`'s row is the one a held Slider Key moves. */
export function useSliderKeyShown(name?: string) {
  return useSyncExternalStore(
    subscribe,
    () => name !== undefined && shown === name,
    () => false
  );
}

let kelvin: { path: string; balance: Balance | null } | null = null;

/** The white balance tool read `balance` (As Shot, in Kelvin) for `path`, or
 * null when the photo has no absolute white balance (the relative sliders). */
export function setKelvinTarget(path: string, balance: Balance | null) {
  kelvin = { path, balance };
}

/** The balance read for `path`; null: relative sliders; undefined: not read. */
export function kelvinTargetFor(path: string): Balance | null | undefined {
  return kelvin?.path === path ? kelvin.balance : undefined;
}

let altUsed = false;

/** Alt was used with a held Slider Key (finer steps): its key up is no tap on
 * the menu bar (`menuBarKeys`, Windows and Linux). */
export function markAltUsed() {
  altUsed = true;
}

/** Whether the Alt key up now ends a use of Alt that was no tap; resets it. */
export function takeAltUsed() {
  const used = altUsed;
  altUsed = false;
  return used;
}
