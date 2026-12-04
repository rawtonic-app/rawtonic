import type { SelectedImage } from '../ui/AppProperties';
import { BRIGHTNESS_CONTROL, initialAdjustmentsFor, type Adjustments } from '../../utils/adjustments';
import { withDevelopDefaults } from '../../utils/developDefaults';
import { toneSliderIn } from '../../utils/pastedVersions';
import { KELVIN_SCALE, shownBalance, type Balance } from '../../utils/whiteBalance';
import { EXPOSURE_KEYS, KELVIN_KEYS, WHOLE_UNIT_KEYS, resolveKeySteps, type KeySteps } from './sliderFeel';

/**
 * Slider Keys (SLK2, G53): hold a letter, then ↑ → / ↓ ← or the wheel step one
 * slider, a drag over the photo moves it. The steps are the sliders' own key
 * steps (`sliderFeel.ts`), so the arrows over a hovered slider, over a focused
 * one and under a held letter move the value the same.
 */

type Label =
  | 'studio.develop.sliders.exposure'
  | 'studio.develop.sliders.contrast'
  | 'studio.develop.sliders.brightness'
  | 'adjustments.color.saturation'
  | 'studio.develop.sliders.highlights'
  | 'studio.develop.sliders.shadows'
  | 'studio.develop.sliders.whites'
  | 'studio.develop.sliders.blacks'
  | 'adjustments.details.clarity'
  | 'adjustments.color.temperature'
  | 'adjustments.color.tint'
  | 'adjustments.color.vibrance'
  | 'adjustments.details.structure'
  | 'adjustments.details.dehaze';

export interface SliderKeySpec {
  /** The slider's name: its keybind is `slider_<name>`, its row `sliderKey`. */
  name: string;
  /** The recipe key (Temperature and Tint: the relative sliders). */
  key: keyof Adjustments & string;
  label: Label;
  min: number;
  max: number;
  /** The control's `step`, which decides the precision of a fine step. */
  step: number;
  keys: KeySteps;
  /** Value change of a drag per pixel. */
  pixel: number;
}

const whole = (name: string, key: keyof Adjustments & string, label: Label): SliderKeySpec => ({
  name,
  key,
  label,
  min: -100,
  max: 100,
  step: 1,
  keys: WHOLE_UNIT_KEYS,
  pixel: 0.25
});

/** In the order of the keybind definitions. Ranges follow the Develop controls
 * (StudioDevelop `control(...)`). */
export const SLIDER_KEYS: SliderKeySpec[] = [
  {
    name: 'exposure',
    key: 'exposure',
    label: 'studio.develop.sliders.exposure',
    min: -5,
    max: 5,
    step: 0.01,
    keys: EXPOSURE_KEYS,
    pixel: 0.005
  },
  whole('contrast', 'contrast', 'studio.develop.sliders.contrast'),
  {
    name: 'brightness',
    key: 'brightness',
    label: 'studio.develop.sliders.brightness',
    ...BRIGHTNESS_CONTROL,
    keys: resolveKeySteps(BRIGHTNESS_CONTROL.step),
    pixel: 0.002
  },
  whole('saturation', 'saturation', 'adjustments.color.saturation'),
  whole('highlights', 'highlights', 'studio.develop.sliders.highlights'),
  whole('shadows', 'shadows', 'studio.develop.sliders.shadows'),
  whole('whites', 'whites', 'studio.develop.sliders.whites'),
  whole('blacks', 'blacks', 'studio.develop.sliders.blacks'),
  whole('clarity', 'clarity', 'adjustments.details.clarity'),
  whole('temperature', 'temperature', 'adjustments.color.temperature'),
  whole('tint', 'tint', 'adjustments.color.tint'),
  whole('vibrance', 'vibrance', 'adjustments.color.vibrance'),
  whole('structure', 'structure', 'adjustments.details.structure'),
  whole('dehaze', 'dehaze', 'adjustments.details.dehaze')
];

export const sliderKeySpec = (action: string) => SLIDER_KEYS.find((spec) => `slider_${spec.name}` === action);

/** What one held slider changes: the value to read and write, its limits and
 * steps. */
export interface SliderTarget {
  spec: SliderKeySpec;
  unit: string;
  min: number;
  max: number;
  keys: KeySteps;
  /** Non-linear drag track (Kelvin), as the slider's. */
  scale?: { toTrack(value: number): number; fromTrack(position: number): number };
  /** The recipe keys `write` sets: a hold that ends at its start value puts
   * them back as they were, so it leaves the recipe as it found it. */
  fields: string[];
  /** The value the target holds in `values` (a photo's or a layer's). */
  read(values: Adjustments): number;
  /** `values` with the value changed. */
  write(values: Adjustments, value: number): Adjustments;
  /** Where Space resets it. */
  reset(defaults: Adjustments): number;
}

/** The photo's Kelvin white balance moves with Temperature and Tint while the
 * white balance tool shows it (a RAW with camera calibration, no layer):
 * otherwise the relative sliders do, as the panel shows. */
const KELVIN_FIELDS = ['whiteBalance', 'wbTemperature', 'wbTint'];

export function sliderTarget(spec: SliderKeySpec, asShot: Balance | null): SliderTarget {
  const relative: SliderTarget = {
    spec,
    unit: '',
    min: spec.min,
    max: spec.max,
    keys: spec.keys,
    fields: [spec.key],
    read: (values) => Number((values as unknown as Record<string, number>)[spec.key] ?? 0),
    write: (values, value) => ({ ...values, [spec.key]: value }),
    reset: (defaults) => Number((defaults as unknown as Record<string, number>)[spec.key] ?? 0)
  };
  if (!asShot) return relative;
  if (spec.name === 'temperature')
    return {
      ...relative,
      unit: 'K',
      fields: KELVIN_FIELDS,
      min: 2000,
      max: 50000,
      keys: KELVIN_KEYS,
      scale: KELVIN_SCALE,
      read: (values) => shownBalance(values, asShot).temperature,
      write: (values, value) => ({
        ...values,
        whiteBalance: 'custom',
        wbTemperature: value,
        wbTint: shownBalance(values, asShot).tint
      }),
      reset: () => asShot.temperature
    };
  if (spec.name === 'tint')
    return {
      ...relative,
      fields: KELVIN_FIELDS,
      min: -150,
      max: 150,
      read: (values) => shownBalance(values, asShot).tint,
      write: (values, value) => ({
        ...values,
        whiteBalance: 'custom',
        wbTemperature: shownBalance(values, asShot).temperature,
        wbTint: value
      }),
      reset: () => asShot.tint
    };
  return relative;
}

/** The decimals a step of `delta` needs (the slider's `boundedValue`). */
export function digitsOf(delta: number) {
  return Math.min(6, Math.max(0, -Math.floor(Math.log10(delta))));
}

/** The value after a change by `delta` (precision of the finer of the control's
 * step and the change, clamped to the range). */
export function steppedValue(target: SliderTarget, current: number, delta: number, step = target.spec.step) {
  const digits = digitsOf(Math.min(step, Math.abs(delta) || step));
  return Number(Math.min(target.max, Math.max(target.min, current + delta)).toFixed(digits));
}

/** Where a drag stands, unrounded, in the target's own coordinates (the
 * value, or the position on Kelvin's track). A drag adds its moves up here,
 * so the way the device groups them does not change where it ends. */
export function dragStart(target: SliderTarget, value: number) {
  return target.scale ? target.scale.toTrack(value) : value;
}

/** `raw` moved by `dx` px (Alt: a tenth), kept within the range. */
export function dragMoved(target: SliderTarget, raw: number, dx: number, alt: boolean) {
  const fine = alt ? 0.1 : 1;
  if (target.scale) {
    const low = target.scale.toTrack(target.min);
    const high = target.scale.toTrack(target.max);
    return Math.min(high, Math.max(low, raw + (dx * fine * (high - low)) / 800));
  }
  return Math.min(target.max, Math.max(target.min, raw + dx * target.spec.pixel * fine));
}

/** A drag's unrounded position as the slider stores it (Alt: a finer step). */
export function dragValue(target: SliderTarget, raw: number, alt: boolean) {
  const value = target.scale ? target.scale.fromTrack(raw) : raw;
  return steppedValue(target, value, 0, alt ? target.spec.step / 10 : target.spec.step);
}

/** The photo's slider defaults: a new edit's with the user's develop defaults,
 * Whites and Shadows in the tone version the edit has (StudioDevelop). */
export function photoDefaultsFor(image: SelectedImage, toneVersion = 1): Adjustments {
  const base = withDevelopDefaults(initialAdjustmentsFor(!!image.isRaw), image.photoDefaults?.resolved);
  const from = (base.toneVersion ?? 1) as number;
  if (from === toneVersion) return base;
  const here = { ...base };
  for (const slider of ['whites', 'shadows'] as const)
    if (typeof here[slider] === 'number') here[slider] = toneSliderIn(slider, here[slider], from, toneVersion);
  return here;
}

/** Pixels of trackpad scroll that make one step. */
export const WHEEL_PIXELS_PER_STEP = 40;

/**
 * Turns wheel events into whole steps. A mouse notch (Windows and Linux send
 * 100 px or a line) is one step; a trackpad's stream of small pixel deltas adds
 * up to a step per 40 px, and no single event gives more than one, so a flick
 * cannot swing a value far. Turning back drops the pixels of the other way.
 */
export function createWheelSteps() {
  let pixels = 0;
  return (event: { deltaY: number; deltaX: number; deltaMode: number }): number => {
    // Shift turns the wheel sideways on macOS and in Chromium.
    const delta = event.deltaY || event.deltaX;
    if (!delta) return 0;
    // Scrolling up raises the value, as Capture One's wheel.
    const direction = delta < 0 ? 1 : -1;
    if (event.deltaMode !== 0) {
      pixels = 0;
      return direction;
    }
    if (Math.sign(pixels) === -direction) pixels = 0;
    pixels += -delta;
    if (Math.abs(pixels) < WHEEL_PIXELS_PER_STEP) return 0;
    pixels -= direction * WHEEL_PIXELS_PER_STEP;
    // What a single event carries beyond one step is dropped.
    if (Math.abs(pixels) >= WHEEL_PIXELS_PER_STEP) pixels = 0;
    return direction;
  };
}
