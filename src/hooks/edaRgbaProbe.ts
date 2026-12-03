import { convertFileSrc, invoke } from '@tauri-apps/api/core';

const MAX_BYTES = 8 * 1024 * 1024;
const HEADER_BYTES = 28;

/** QA-only reply after the normal region header. Verify mode also carries
 * the baseline PNG of this very frame, outside the timed runs. */
export async function loadProbeFrame(bytes: ArrayBuffer): Promise<ImageData> {
  if (bytes.byteLength < HEADER_BYTES) throw new Error('Incomplete QA RGBA header');
  const header = new DataView(bytes);
  const width = header.getUint32(4, true);
  const height = header.getUint32(8, true);
  const size = width * height * 4;
  if (size <= 0 || size > MAX_BYTES) throw new Error('Invalid QA RGBA frame size');

  const hex = Array.from(new Uint8Array(bytes, 12, 16), (byte) => byte.toString(16).padStart(2, '0')).join('');
  const token = [hex.slice(0, 8), hex.slice(8, 12), hex.slice(12, 16), hex.slice(16, 20), hex.slice(20)].join('-');
  const response = await fetch(convertFileSrc(token, 'rawtonic-eda-rgba'), {
    cache: 'no-store',
    signal: AbortSignal.timeout(2000)
  });
  if (!response.ok) throw new Error(`QA RGBA fetch returned ${response.status}`);
  const raw = await response.arrayBuffer();
  if (raw.byteLength !== size) throw new Error('Incomplete QA RGBA frame');
  const data = new ImageData(new Uint8ClampedArray(raw), width, height);

  if (bytes.byteLength > HEADER_BYTES) {
    const png = await createImageBitmap(new Blob([bytes.slice(HEADER_BYTES)], { type: 'image/png' }));
    try {
      const canvas = document.createElement('canvas');
      canvas.width = width;
      canvas.height = height;
      const context = canvas.getContext('2d', { willReadFrequently: true });
      if (!context || png.width !== width || png.height !== height) throw new Error('Invalid QA reference frame');
      context.putImageData(data, 0, 0);
      const rgba = context.getImageData(0, 0, width, height).data;
      context.drawImage(png, 0, 0);
      const expected = context.getImageData(0, 0, width, height).data;
      if (!expected.every((byte, index) => byte === rgba[index])) throw new Error('QA PNG/RGBA pixel mismatch');
      void invoke('frontend_log', {
        level: 'info',
        message: `[PERF] ${JSON.stringify({ stage: 'eda_rgba_equal', width, height, epoch_ms: Date.now() })}`
      }).catch(() => {});
    } finally {
      png.close();
    }
  }

  return data;
}
