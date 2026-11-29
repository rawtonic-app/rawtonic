import { installMockIpc } from './mockIpc';

// The mock must exist before any module that reads __TAURI_INTERNALS__ is evaluated.
installMockIpc();

void (async () => {
  await import('./boot');
})();
