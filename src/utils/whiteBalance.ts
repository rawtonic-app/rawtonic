import { invoke } from '@tauri-apps/api/core';
import { Invokes, type SelectedImage } from '../components/ui/AppProperties';
import { useEditorStore } from '../store/useEditorStore';
import { isNegativeActive, type Adjustments } from './adjustments';
import { browserSamplePoint, type SampleRegion } from './pointerSample';

type Rgb = [number, number, number];

interface PreviewSample {
  image: SelectedImage;
  adjustments: Adjustments;
  normalizedX: number;
  normalizedY: number;
  useWgpu: boolean;
  finalPreviewUrl: string | null;
  /** Linux at 100 %: the region frame over the whole frame. */
  finalRegion?: SampleRegion | null;
  /** The loupe already read this browser patch. Undefined for a click. */
  browserMean?: Rgb | null;
}

export type WhiteBalancePick =
  | { temperature: number; tint: number }
  | { whiteBalance: 'custom'; wbTemperature: number; wbTint: number; temperature: 0; tint: 0 };

function sampleRenderedImage(url: string, x: number, y: number): Promise<Rgb | null> {
  return new Promise((resolve, reject) => {
    const image = new Image();
    image.crossOrigin = 'Anonymous';
    image.onload = () => {
      try {
        const centerX = Math.floor(x * image.width);
        const centerY = Math.floor(y * image.height);
        const left = Math.max(0, centerX - 5);
        const top = Math.max(0, centerY - 5);
        const width = Math.min(image.width, centerX + 6) - left;
        const height = Math.min(image.height, centerY + 6) - top;
        if (width <= 0 || height <= 0) {
          resolve(null);
          return;
        }
        const canvas = document.createElement('canvas');
        canvas.width = 11;
        canvas.height = 11;
        const context = canvas.getContext('2d', { willReadFrequently: true });
        if (!context) {
          resolve(null);
          return;
        }
        context.drawImage(image, left, top, width, height, 0, 0, width, height);
        const data = context.getImageData(0, 0, width, height).data;
        const sum: Rgb = [0, 0, 0];
        for (let index = 0; index < data.length; index += 4) {
          sum[0] += data[index];
          sum[1] += data[index + 1];
          sum[2] += data[index + 2];
        }
        const count = data.length / 4;
        resolve(count ? (sum.map((channel) => channel / count) as Rgb) : null);
      } catch (error) {
        reject(error);
      }
    };
    image.onerror = () => reject(new Error('Could not read the developed preview.'));
    image.src = url;
  });
}

/** The recipe's white balance responses (`temperatureVersion`, `tintVersion`). */
export type WhiteBalanceVersions = Pick<Partial<Adjustments>, 'temperatureVersion' | 'tintVersion'>;

/** What of a recipe decides how its Kelvin balance is solved (crates/engine
 * `camera_profile::KelvinRecipe`): its `renderVersion` (23: limited at very
 * warm magenta settings; 24: with the camera profile's own matrices) and the
 * camera profile and tone mapper that say whether a profile renders it. */
export type KelvinRecipe = { renderVersion: number | null; cameraProfile: string | null; toneMapper: string | null };

export function kelvinRecipe(adjustments: {
  renderVersion?: number;
  cameraProfile?: string;
  toneMapper?: string;
}): KelvinRecipe {
  return {
    renderVersion: adjustments.renderVersion ?? null,
    cameraProfile: adjustments.cameraProfile ?? null,
    toneMapper: adjustments.toneMapper ?? null
  };
}

const clamp100 = (value: number) => Math.max(-100, Math.min(100, value));

/** Temperature and Tint that make linear `rgb` neutral under the shader's
 * white balance (`apply_white_balance`, temperature / 25 and tint / 100):
 * gains (1 + 0.2T, 1 + 0.05T, 1 − 0.2T) · (1 + 0.25t, 1 − 0.25t, 1 + 0.25t).
 * Temperature equalises red and blue, Tint then green with them. Solved on
 * the input before any adjustment, the result is absolute: it does not depend
 * on the current white balance, exposure, contrast or curves. With
 * `temperatureVersion` 2 (`apply_white_balance_v2`) the slider reaches those
 * gains through its warm compression T − T²/16 and adds magenta to Tint
 * (0.025·(T + T²) warm, 0.025·T² cool); with `tintVersion` 2 Tint itself
 * acts ×1.55 towards green and ×1.9 towards magenta. Their brightness change
 * leaves the colour neutral. */
export function neutralWhiteBalance([r, g, b]: Rgb, versions: WhiteBalanceVersions = {}) {
  if (!(r > 1e-6 && g > 1e-6 && b > 1e-6)) return null;
  const coupled = (versions.temperatureVersion ?? 1) >= 2;
  const travel = (versions.tintVersion ?? 1) >= 2;
  const k = b / r;
  // Version 2's warmest gains are version 1's at +75.
  const t = Math.max(-4, Math.min(coupled ? 3 : 4, (5 * (k - 1)) / (k + 1)));
  const green = (1 + 0.05 * t) * g;
  const red = (1 + 0.2 * t) * r;
  const tint = (4 * (green - red)) / (green + red);
  const slider = coupled && t > 0 ? 8 - Math.sqrt(64 - 16 * t) : t;
  const magenta = !coupled ? 0 : t > 0 ? 0.025 * (t + t * t) : 0.025 * t * t;
  const internal = tint - magenta;
  const scale = travel ? (internal < 0 ? 1.55 : 1.9) : 1;
  return { temperature: clamp100(25 * slider), tint: clamp100((100 * internal) / scale) };
}

/** [`neutralWhiteBalance`] in the sliders' whole steps (a picked 1.6009 is
 * noise, and does not fit the value field). */
export function neutralSliders(rgb: Rgb, versions: WhiteBalanceVersions = {}) {
  const exact = neutralWhiteBalance(rgb, versions);
  return exact && { temperature: Math.round(exact.temperature), tint: Math.round(exact.tint) };
}

/** Auto white balance for `image`, as recipe values. RAWs: the Kelvin and
 * tint of the backend's Auto (fitted to Camera Raw's), relative sliders
 * cleared. Files without a camera calibration (JPEG, TIFF, some 4-colour
 * sensors) and film negatives (`adjustments.negative`): the relative sliders
 * that neutralise the preview's grey world. `null` while the photo's preview
 * is not ready or when the negative conversion changed while sampling. */
export async function autoWhiteBalance(
  image: SelectedImage,
  adjustments: Partial<Adjustments> = {}
): Promise<Partial<Adjustments> | null> {
  // A film negative's camera white balance describes the light through the
  // film, not the scene: its positive is balanced on the preview's grey world.
  const negative = isNegativeActive(adjustments);
  const startNeg = adjustments.negative ?? null;
  if (image.isRaw && !negative) {
    const kelvin = await invoke<{ temperature: number; tint: number } | null>(Invokes.AutoWhiteBalance, {
      path: image.path,
      recipe: kelvinRecipe(adjustments)
    });
    if (kelvin) {
      return { whiteBalance: 'auto', wbTemperature: kelvin.temperature, wbTint: kelvin.tint, temperature: 0, tint: 0 };
    }
  }
  const hasRecipe = Object.keys(adjustments).length > 0;
  const grey = await invoke<Rgb | null>(Invokes.SamplePreviewGreyWorld, {
    path: image.path,
    ...(hasRecipe ? { jsAdjustments: adjustments } : {})
  });
  const current = useEditorStore.getState();
  if (hasRecipe && current.selectedImage?.path === image.path && (current.adjustments.negative ?? null) !== startNeg) {
    return null;
  }
  return grey && withoutKelvin(neutralSliders(grey, adjustments), image.isRaw && negative);
}

/** A relative balance solved on the preview's input for a RAW film negative:
 * its Kelvin balance (a matrix the renderer applies after the conversion,
 * on the sampled input) goes back to As Shot, so the solve holds exactly. */
function withoutKelvin<T extends Partial<Adjustments> | null>(balance: T, rawNegative: boolean): T {
  return balance && rawNegative ? { ...balance, whiteBalance: 'asShot' as const } : balance;
}

export async function whiteBalanceForCurrentPreview(request: PreviewSample): Promise<WhiteBalancePick | null> {
  const stillCurrent = () => {
    const current = useEditorStore.getState();
    return (
      current.selectedImage === request.image &&
      current.selectedImage?.isReady &&
      current.adjustments === request.adjustments
    );
  };
  if (
    !stillCurrent() ||
    !Number.isFinite(request.normalizedX) ||
    !Number.isFinite(request.normalizedY) ||
    request.normalizedX < 0 ||
    request.normalizedX > 1 ||
    request.normalizedY < 0 ||
    request.normalizedY > 1
  )
    return null;

  // The native display: sample the preview's linear input before any
  // adjustment and solve exactly (sampling the developed pixels let contrast,
  // saturation and curves exaggerate the cast).
  if (request.useWgpu) {
    const linear = await invoke<Rgb | null>(Invokes.SamplePreviewWhiteBalance, {
      path: request.image.path,
      normalizedX: request.normalizedX,
      normalizedY: request.normalizedY,
      jsAdjustments: request.adjustments
    });
    if (!linear || !stillCurrent()) return null;
    // RAWs: the white balance in Kelvin and tint, from the camera's own
    // calibration (Lightroom's eyedropper); the relative sliders go to zero.
    // A film negative's positive takes the relative sliders, which act on it
    // exactly.
    if (request.image.isRaw && !isNegativeActive(request.adjustments)) {
      // The recipe says how it solves Kelvin (`kelvinRecipe`), so the pick
      // renders the patch neutral.
      const kelvin = await invoke<{ temperature: number; tint: number } | null>(Invokes.WhiteBalanceFromSample, {
        imagePath: request.image.path,
        rgb: linear,
        recipe: kelvinRecipe(request.adjustments)
      }).catch(() => null);
      if (!stillCurrent()) return null;
      if (kelvin && Number.isFinite(kelvin.temperature) && Number.isFinite(kelvin.tint)) {
        return {
          whiteBalance: 'custom' as const,
          wbTemperature: kelvin.temperature,
          wbTint: kelvin.tint,
          temperature: 0,
          tint: 0
        };
      }
    }
    return withoutKelvin(
      neutralSliders(linear, request.adjustments),
      request.image.isRaw && isNegativeActive(request.adjustments)
    );
  }
  // The CPU-rendered fallback only has the developed image: correct the
  // remaining cast there on top of the current values. A camera JPEG is only a
  // loading placeholder, so never sample its embedded thumbnail.
  const target = browserSamplePoint(
    request.finalPreviewUrl,
    request.finalRegion,
    request.normalizedX,
    request.normalizedY
  );
  const rgb =
    request.browserMean !== undefined
      ? request.browserMean
      : target
        ? await sampleRenderedImage(target.url, target.x, target.y)
        : null;
  if (!rgb || !stillCurrent()) return null;
  const correction = neutralWhiteBalance(
    rgb.map((channel) => Math.pow(channel / 255, 2.2)) as Rgb,
    request.adjustments
  );
  if (!correction) return null;
  return {
    temperature: Math.round(clamp100((request.adjustments.temperature ?? 0) + correction.temperature)),
    tint: Math.round(clamp100((request.adjustments.tint ?? 0) + correction.tint))
  };
}

/** Lightroom's white balance presets for RAWs (Kelvin, tint); kept in step
 * with `kelvin_white_balance` in image_processing.rs. */
export const WHITE_BALANCE_PRESETS = {
  daylight: { label: 'Daylight', temperature: 5500, tint: 10 },
  cloudy: { label: 'Cloudy', temperature: 6500, tint: 10 },
  shade: { label: 'Shade', temperature: 7500, tint: 10 },
  tungsten: { label: 'Tungsten', temperature: 2850, tint: 0 },
  fluorescent: { label: 'Fluorescent', temperature: 3800, tint: 21 },
  flash: { label: 'Flash', temperature: 5500, tint: 0 }
} as const;

/**
 * The Kelvin slider's track. Lightroom's drag travel from As Shot (measured
 * on one RAW, 150 pt track, notes: benchmark-results/uxv-slider-use-test-
 * 2026-11-10, `lr_feel.tsv`; one start point, so only the travel near As Shot is
 * measured, the rest is design): 4050 K → 6093 K at +30 pt and 8314 K at +60 pt,
 * which a position linear in K^0.75 follows to within 0.2 % (a pure mired
 * track reached 6811 K and 21680 K there). Above `KNEE` the remaining track
 * (the last fifth) compresses 10 000 K → 50 000 K logarithmically, so the
 * whole range stays reachable by dragging. Only the slider's geometry: a
 * stored Kelvin means what it meant before, keys and the field stay in K.
 */
const POWER = 0.75;
const KNEE = 10000;
/** Track units from the left end (2000 K) to 50 000 K: 150 pt at ~6.04 per pt. */
const TAIL_UNITS = 205;
const knee = KNEE ** POWER;
const tail = Math.log(50000 / KNEE);
export const KELVIN_SCALE = {
  toTrack: (kelvin: number) => {
    const k = Math.max(kelvin, 1);
    return k <= KNEE ? k ** POWER : knee + (TAIL_UNITS * Math.log(k / KNEE)) / tail;
  },
  fromTrack: (position: number) =>
    Math.round(
      position <= knee ? Math.max(position, 1) ** (1 / POWER) : KNEE * Math.exp(((position - knee) * tail) / TAIL_UNITS)
    )
};

/** A Kelvin white balance: temperature in K, tint on the −150…150 scale. */
export interface Balance {
  temperature: number;
  tint: number;
}

/** The Kelvin balance the white balance tool shows for a recipe: its own
 * custom or auto values, a light preset's, else the camera's As Shot. */
export function shownBalance(
  values: { whiteBalance?: string; wbTemperature?: number; wbTint?: number },
  asShot: Balance
): Balance {
  const mode = values.whiteBalance ?? 'asShot';
  if ((mode === 'custom' || mode === 'auto') && values.wbTemperature !== undefined)
    return { temperature: values.wbTemperature, tint: values.wbTint ?? 0 };
  return mode in WHITE_BALANCE_PRESETS ? WHITE_BALANCE_PRESETS[mode as keyof typeof WHITE_BALANCE_PRESETS] : asShot;
}

/** The camera's As Shot balance in the Kelvin of the matrices that solve the
 * recipe's balance (a camera profile's own from renderVersion 24); null for
 * photos without an absolute white balance. */
export function fetchAsShot(
  imagePath: string,
  recipe: { renderVersion?: number; cameraProfile?: string; toneMapper?: string }
): Promise<Balance | null> {
  return invoke<Balance | null>(Invokes.WhiteBalanceInfo, { imagePath, recipe: kelvinRecipe(recipe) }).then(
    (info) => info ?? null
  );
}
