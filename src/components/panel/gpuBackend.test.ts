// SPDX-License-Identifier: AGPL-3.0-or-later
import { describe, expect, it } from 'vitest';
import i18n from 'i18next';
import en from '../../i18n/locales/en.json';
import { GpuBackendStatus, backendNames, gpuNoticeText, leftOutText } from './gpuBackend';

await i18n.init({ lng: 'en', resources: { en: { translation: en } }, interpolation: { escapeValue: false } });
const t = i18n.t;

const status = (over: Partial<GpuBackendStatus>): GpuBackendStatus => ({
  inUse: 'dx12',
  adapter: 'GPU',
  step: 'fellBack',
  avoided: 'vulkan',
  crashed: 'vulkan',
  crashedOn: '2026-11-06',
  keptAtOnce: false,
  fallbackFailed: false,
  notice: null,
  ...over
});

describe('GPU backend fallback notice', () => {
  it('names the backends', () => {
    expect(backendNames('vulkan,dx12', t)).toBe('Vulkan / DirectX 12');
    expect(backendNames('', t)).toBe('');
  });

  it('names the backend that crashed and the one used now', () => {
    const once = gpuNoticeText(
      status({
        notice: {
          kind: 'fellBack',
          crashed: 'vulkan',
          stage: 'device',
          avoid: 'vulkan',
          kept: false,
          keptAtOnce: false
        }
      }),
      t
    );
    expect(once).toContain('with Vulkan last time');
    expect(once).toContain('uses DirectX 12 for now');
    const kept = gpuNoticeText(
      status({
        notice: { kind: 'fellBack', crashed: 'vulkan', stage: 'device', avoid: 'vulkan', kept: true, keptAtOnce: false }
      }),
      t
    );
    expect(kept).toContain('keeps using DirectX 12');
    expect(kept).toContain('Use automatic again');
  });

  it('does not say "again" when a crash compiling the first processor was kept at once', () => {
    const atOnce = gpuNoticeText(
      status({
        step: 'kept',
        keptAtOnce: true,
        notice: { kind: 'fellBack', crashed: 'vulkan', stage: 'compile', avoid: 'vulkan', kept: true, keptAtOnce: true }
      }),
      t
    );
    expect(atOnce).toContain('the graphics driver prepared Vulkan last time');
    expect(atOnce).toContain('now uses DirectX 12 instead');
    expect(atOnce).toContain('Use automatic again stops leaving Vulkan out');
    expect(atOnce).not.toContain('crashed again');
  });

  it('says when no GPU started and when the crashed backend is not known', () => {
    const none = gpuNoticeText(
      status({
        inUse: null,
        notice: { kind: 'fellBack', crashed: '', stage: 'unknown', avoid: '', kept: false, keptAtOnce: false }
      }),
      t
    );
    expect(none).toContain('uses no graphics processor now');
  });

  it('mentions an OpenGL preference and says nothing without a notice', () => {
    expect(gpuNoticeText(status({ notice: { kind: 'openGlPreference' } }), t)).toContain('OpenGL');
    expect(gpuNoticeText(status({ notice: { kind: 'openGlUnavailable' } }), t)).toContain('set to Auto now');
    expect(gpuNoticeText(status({ notice: null }), t)).toBeNull();
  });
});

describe('a fallback that could not start', () => {
  const keptVulkan = {
    kind: 'fellBack',
    crashed: 'vulkan',
    stage: 'compile',
    avoid: 'vulkan',
    kept: true,
    keptAtOnce: true
  } as const;

  it('says the other backend did not start and that the next start tries the first again', () => {
    const failed = status({ inUse: null, step: 'kept', keptAtOnce: true, fallbackFailed: true, notice: keptVulkan });
    const notice = gpuNoticeText(failed, t);
    expect(notice).toContain('no other graphics backend could start');
    expect(notice).toContain('next start tries Vulkan again');
    expect(notice).not.toContain('from now on');
    expect(notice).not.toContain('no graphics processor');
    const line = leftOutText(failed, t);
    expect(line).toContain('no other graphics backend could start');
    expect(line).toContain('next start tries Vulkan again');
    expect(line).not.toContain('until you use automatic again');
  });

  it('keeps the kept and left-out lines otherwise, without saying the crash recurs', () => {
    const kept = status({ step: 'kept', keptAtOnce: true, notice: keptVulkan });
    const notice = gpuNoticeText(kept, t);
    expect(notice).toContain('now uses DirectX 12 instead');
    expect(notice).not.toMatch(/usually|every start/);
    expect(leftOutText(kept, t)).toContain('is left out until you use automatic again');
    expect(leftOutText(kept, t)).not.toMatch(/usually|again at/);
    expect(leftOutText(status({ step: 'fellBack' }), t)).toContain('until the next start');
    expect(leftOutText(status({ step: 'clean' }), t)).toBeNull();
  });
});
