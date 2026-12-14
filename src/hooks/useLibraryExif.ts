import { Invokes } from '../components/ui/AppProperties';
import { useEffect } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useLibraryStore } from '../store/useLibraryStore';

// Bound each reply (full EXIF can be large) and allow a folder change to
// cancel further reads. Publish once so the library only has to sort once.
const batchSize = 2048;

export function useLibraryExif(required: boolean) {
  const folder = useLibraryStore((s) => s.currentFolderPath);
  const album = useLibraryStore((s) => s.activeAlbumId);
  const count = useLibraryStore((s) => s.imageList.length);
  const missing = useLibraryStore((s) => required && s.imageList.some((image) => image.exif == null));
  useEffect(() => {
    if (!required || !missing) return;
    let cancelled = false;
    const paths = useLibraryStore
      .getState()
      .imageList.filter((image) => image.exif == null)
      .map((image) => image.path);
    void (async () => {
      const results = new Map<string, Record<string, string>>();
      for (let i = 0; i < paths.length && !cancelled; i += batchSize) {
        const chunk = paths.slice(i, i + batchSize);
        try {
          const data = await invoke<Record<string, Record<string, string>>>(Invokes.ReadExifForPaths, { paths: chunk });
          if (cancelled) return;
          for (const path of chunk) results.set(path, data[path] ?? {});
        } catch (error) {
          console.error('Failed to load requested library EXIF:', error);
          break;
        }
      }
      if (cancelled || !results.size) return;
      useLibraryStore.getState().setLibrary((state) => ({
        imageList: state.imageList.map((image) => {
          const exif = results.get(image.path);
          return exif && image.exif == null ? { ...image, exif } : image;
        })
      }));
    })();
    return () => {
      cancelled = true;
    };
  }, [required, missing, folder, album, count]);
}
