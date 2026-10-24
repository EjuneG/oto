/**
 * Tauri v2 Bridge for Cassette v2.
 *
 * Bridges Tauri's global `window.__TAURI__` IPC & Event bus to both:
 *   1. Direct `tauriInvoke(cmd, args)` calls used by our local-first API & Rust audio adapter
 *   2. The legacy `window.electronAPI` interface expected by Studio Cassette UI
 *      components (`MiniPlayer.vue`, `ModalAddFromLink.vue`, `Player.vue`, etc.)
 */

function getTauri() {
  return typeof window !== 'undefined' ? window.__TAURI__ : null;
}

export function isTauriEnv() {
  const tauri = getTauri();
  return Boolean(tauri?.core?.invoke);
}

export async function tauriInvoke(cmd, args = {}) {
  const tauri = getTauri();
  if (tauri?.core?.invoke) {
    return tauri.core.invoke(cmd, args);
  }
  // Web Host mode fallback (iOS Safari / mobile / LAN browser)
  const resp = await fetch('/__oto/invoke', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ cmd, args }),
  });
  if (!resp.ok) {
    throw new Error(`HTTP ${resp.status} invoking ${cmd}`);
  }
  const json = await resp.json();
  if (json && json.ok === false) {
    throw new Error(json.error || `Command ${cmd} failed`);
  }
  return json ? json.data : null;
}

export async function tauriListen(event, handler) {
  const tauri = getTauri();
  if (!tauri?.event?.listen) {
    return () => {};
  }
  return tauri.event.listen(event, e => {
    handler(e.payload);
  });
}

export function startWindowDrag() {
  const tauri = getTauri();
  try {
    tauri?.window?.getCurrentWindow?.()?.startDragging?.();
  } catch (e) {
    console.warn('[tauriBridge] startDragging failed:', e);
  }
}

const listeners = new Map();

export function installTauriBridge() {
  if (typeof window === 'undefined') return;
  if (window.electronAPI && window.electronAPI.__isTauriBridge) return;

  const api = {
    __isTauriBridge: true,
    send(channel, ...args) {
      if (!isTauriEnv() && channel !== 'settings') return;
      const payload = args.length <= 1 ? args[0] ?? null : args;
      tauriInvoke('ipc_send', { channel, payload }).catch(err => {
        console.debug(`[tauriBridge] ipc_send(${channel}) error:`, err);
      });
    },
    invoke(channel, ...args) {
      return tauriInvoke('ipc_invoke', { channel, args });
    },
    on(channel, callback) {
      if (typeof callback !== 'function') return callback;
      let unlistenPromise = tauriListen(channel, payload => {
        callback(payload);
      });
      if (!listeners.has(channel)) {
        listeners.set(channel, new Map());
      }
      listeners.get(channel).set(callback, unlistenPromise);
      return callback;
    },
    removeListener(channel, callback) {
      const chMap = listeners.get(channel);
      if (!chMap) return;
      const unlistenPromise = chMap.get(callback);
      if (unlistenPromise) {
        chMap.delete(callback);
        Promise.resolve(unlistenPromise).then(unlisten => {
          if (typeof unlisten === 'function') unlisten();
        });
      }
    },
  };

  window.electronAPI = api;
  window.ipcRenderer = api;
}

installTauriBridge();
