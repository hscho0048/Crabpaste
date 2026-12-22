import { invoke, onStateChanged } from "./api.js";

// The agent reports changes itself; this only covers a missed event.
const FALLBACK_INTERVAL_MS = 5000;

const state = { health: null, snapshot: null, error: null };
const listeners = new Set();
let running = null;
let again = false;
let lastSeen = "";

export function getState() {
  return state;
}

export function subscribe(listener) {
  listeners.add(listener);
}

/** Reads the agent's state; calls made meanwhile share one follow-up read. */
export function refresh() {
  if (running) {
    again = true;
    return running;
  }
  running = read().finally(() => {
    running = null;
    if (again) {
      again = false;
      refresh();
    }
  });
  return running;
}

async function read() {
  try {
    state.health = await invoke("get_runtime_health");
    state.snapshot = state.health.agentOk ? await invoke("get_snapshot") : null;
    state.error = null;
  } catch (error) {
    state.error = error;
  }
  const seen = JSON.stringify(state, (key, value) => (key === "last_seen_epoch_s" ? undefined : value));
  if (seen !== lastSeen) {
    lastSeen = seen;
    notify();
  }
}

export function notify() {
  for (const listener of listeners) listener(state);
}

export function start() {
  onStateChanged(refresh);
  refresh();
  setInterval(refresh, FALLBACK_INTERVAL_MS);
  // A window that was hidden in the tray catches up at once.
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) refresh();
  });
}
