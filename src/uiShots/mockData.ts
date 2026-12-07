import type { ImageFile } from '../components/ui/AppProperties';
import type { FolderTree } from '../utils/folderTree';
import type { SessionSummary } from '../components/session/SessionWorkspace';

/** A grid of photographs for the library views. */
export function fakeImages(count = 36): ImageFile[] {
  const cameras = ['NIKON Z f', 'Canon EOS R6', 'SONY ILCE-7M4', 'FUJIFILM X-T5'];
  return Array.from({ length: count }, (_, i) => ({
    path: `/Demo/Session/Capture/DSC_${String(1000 + i)}.${i % 5 === 4 ? 'jpg' : 'nef'}`,
    modified: 1_764_000_000 + i * 90,
    is_edited: i % 3 === 0,
    rating: i % 6,
    tags: i % 4 === 0 ? ['color:red', 'portrait'] : null,
    exif: {
      Make: cameras[i % 4].split(' ')[0],
      Model: cameras[i % 4],
      LensModel: 'NIKKOR Z 24-70mm f/2.8 S',
      FNumber: '2.8',
      ExposureTime: '1/250',
      PhotographicSensitivity: '400',
      FocalLength: '50',
      DateTimeOriginal: '2026:11:2' + (i % 9) + ' 10:' + String(10 + (i % 50)) + ':00'
    },
    is_virtual_copy: false,
    is_cloud_placeholder: false,
    is_raw: i % 5 !== 4,
    group_id: null
  }));
}

export const SESSION_DIR = '/Demo/Session';

export function sessionSummary(mode: 'session' | 'catalog' = 'session', assets = 48): SessionSummary {
  return {
    directory: SESSION_DIR,
    manifest: {
      name: 'Wedding Anna & Tom',
      mode,
      capture: mode === 'session' ? 'Capture' : 'Photos',
      output: 'Output',
      selects: 'Selects'
    },
    folders: [],
    assets,
    picked: 6,
    rated: 12,
    xmp_pending: 0,
    missing: 0
  };
}

export function folderTree(mode: 'session' | 'catalog' = 'session', assets = 48): FolderTree {
  const dir = (name: string, imageCount: number): FolderTree => ({
    name,
    path: `${SESSION_DIR}/${name}`,
    isDir: true,
    children: [],
    imageCount,
    directImageCount: imageCount,
    hasSubdirs: false
  });
  const names =
    mode === 'session'
      ? [
          ['Capture', assets],
          ['Selects', 6],
          ['Output', 4]
        ]
      : [
          ['Photos', assets],
          ['Output', 4]
        ];
  return {
    name: 'Wedding Anna & Tom',
    path: SESSION_DIR,
    isDir: true,
    imageCount: assets + (mode === 'session' ? 10 : 4),
    directImageCount: 0,
    hasSubdirs: true,
    children: names.map(([n, c]) => dir(n as string, c as number))
  };
}
