// Stand-in for the Tauri backend of the UI-shots harness (docs/DEVELOPMENT.md "UI shots"): the
// app runs in a plain browser, every command is answered from this table. A command without an
// entry answers null and is listed in `window.__uiShots.unmocked`, so a state that needs more
// says so instead of silently showing an empty panel.

type Handler = (args: Record<string, unknown> | undefined) => unknown;

export const handlers: Record<string, Handler> = {};
export const fileSources = new Map<string, string>();
export const unmocked = new Set<string>();
export const calls: Array<{ cmd: string; args: unknown }> = [];

let callbackId = 1;

export function installMockIpc(): void {
  const w = window as unknown as Record<string, unknown>;
  const listeners = new Map<number, { event: string; handler: number }>();
  w.__TAURI_INTERNALS__ = {
    metadata: {
      currentWindow: { label: 'main' },
      currentWebview: { label: 'main', windowLabel: 'main' }
    },
    transformCallback(callback: (payload: unknown) => void) {
      const id = callbackId++;
      w[`_${id}`] = callback;
      return id;
    },
    unregisterCallback() {},
    convertFileSrc: (path: string) => fileSources.get(path) ?? path,
    async invoke(cmd: string, args?: Record<string, unknown>) {
      calls.push({ cmd, args });
      if (cmd === 'plugin:event|listen') {
        const id = callbackId++;
        listeners.set(id, { event: String(args?.event), handler: Number(args?.handler) });
        return id;
      }
      if (cmd.startsWith('plugin:event|')) return null;
      if (cmd === 'plugin:window|is_fullscreen' || cmd === 'plugin:window|is_maximized') return false;
      const handler = handlers[cmd];
      if (handler) return handler(args);
      unmocked.add(cmd);
      return null;
    }
  };
  w.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
  w.isTauri = true;
  /** Delivers an event to the app's `listen()` callbacks. */
  (w as { __uiShotsEmit?: (event: string, payload: unknown) => void }).__uiShotsEmit = (event, payload) => {
    for (const { event: name, handler } of listeners.values()) {
      if (name === event) (w[`_${handler}`] as (e: unknown) => void)?.({ event, id: 0, payload });
    }
  };
}
