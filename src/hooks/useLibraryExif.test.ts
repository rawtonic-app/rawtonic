// @vitest-environment jsdom
import { act, cleanup, renderHook } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { useLibraryExif } from './useLibraryExif';
import { useLibraryStore } from '../store/useLibraryStore';
import type { ImageFile } from '../components/ui/AppProperties';
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});
it('does no background RAW reads for ordinary browsing and discards a stale EXIF response', async () => {
  const images = Array.from({ length: 20596 }, (_, i) => ({
    path: `/image-${i}.RAF`,
    exif: null
  })) as ImageFile[];
  useLibraryStore.getState().setLibrary({
    imageList: images,
    currentFolderPath: '/first',
    activeAlbumId: null
  });
  let resolve!: (value: Record<string, Record<string, string>>) => void;
  vi.mocked(invoke).mockImplementation(
    () =>
      new Promise((r) => {
        resolve = r;
      })
  );
  const { rerender } = renderHook(({ required }) => useLibraryExif(required), {
    initialProps: { required: false }
  });
  expect(invoke).not.toHaveBeenCalled();
  rerender({ required: true });
  expect(invoke).toHaveBeenCalledTimes(1);
  expect((vi.mocked(invoke).mock.calls[0][1] as { paths: string[] }).paths).toHaveLength(2048);
  rerender({ required: false });
  await act(async () => resolve({ '/image-0.RAF': { ISO: '100' } }));
  expect(useLibraryStore.getState().imageList).toBe(images);
  expect(invoke).toHaveBeenCalledTimes(1);
});

it('publishes all batches once and keeps edits made during the read', async () => {
  const images = Array.from({ length: 2049 }, (_, i) => ({ path: String(i), exif: null })) as ImageFile[];
  const store = useLibraryStore.getState();
  store.setLibrary({ imageList: images });
  const date = { DateTimeOriginal: '2026:01:02 12:00:00' };
  let finish!: (value: Record<string, Record<string, string>>) => void;
  vi.mocked(invoke)
    .mockResolvedValueOnce({ '0': date, '1': date })
    .mockImplementationOnce(() => new Promise((resolve) => (finish = resolve)));
  await act(async () => {
    renderHook(() => useLibraryExif(true));
  });
  expect(invoke).toHaveBeenCalledTimes(2);
  expect(useLibraryStore.getState().imageList).toBe(images);
  const edited = { DateTimeOriginal: '2025:01:02 12:00:00' };
  act(() => store.setLibrary({ imageList: [{ ...images[0], exif: edited }, ...images.slice(1)] }));
  await act(async () => finish({ '2048': date }));
  const loaded = useLibraryStore.getState().imageList;
  expect(loaded[0].exif).toBe(edited);
  expect(loaded[1].exif).toEqual(date);
  expect(loaded[2].exif).toEqual({});
  expect(loaded[2048].exif).toEqual(date);
});
