/**
 * A settled frame can be shown before everything it needs is there, and
 * better a moment later: the fit view once the app has built the export's
 * colour noise reduction from the full-resolution photo
 * (src-tauri/src/color_noise_view.rs), a released tone or geometry control
 * once the photo's tone measures for it are in (editor_preview.rs,
 * `MEASURES_READY_EVENT`). On the native display the app shows that frame
 * itself; previews in the webview (Linux, "Direct WGPU Render" off) are
 * answers to the editor's requests, so the app reports it and the editor
 * asks for the frame again. `render(path)` runs for each report; returns
 * the stop.
 */
import { listen } from '@tauri-apps/api/event';

const EVENTS = ['color-noise-view-ready', 'settled-frame-measures-ready'];

export function onSettledFrameReady(render: (path: string) => void): () => void {
  // Without the native app (tests, `npm run dev`) there is no event.
  const unlisten = EVENTS.map((name) =>
    listen<{ path: string }>(name, (event) => {
      render(event.payload.path);
    }).catch(() => undefined)
  );
  return () => unlisten.forEach((stop) => void stop.then((run) => run?.()));
}
