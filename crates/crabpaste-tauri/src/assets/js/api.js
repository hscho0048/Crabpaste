const tauri = window.__TAURI__;

export const invoke = tauri?.core?.invoke ?? (async () => {
  throw new Error("Tauri API is unavailable.");
});

export function onStateChanged(listener) {
  tauri?.event?.listen("state-changed", listener);
}
