import { invoke } from "./api.js";

const POLL_INTERVAL_MS = 3000;

const state = {
  health: null,
  info: null,
  peers: [],
  discovered: [],
  debug: null,
  transfers: [],
  error: null
};

let activeRoute = "dashboard";
let lastDigest = "";
let requestSeq = 0;
// A forced notify must survive being superseded by a newer request.
let pendingForceNotify = false;
let timer = null;
const listeners = new Set();

export function setActiveRoute(routeId) {
  activeRoute = routeId || "dashboard";
}

export function getSnapshot() {
  return state;
}

export function subscribe(listener) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function notify() {
  for (const listener of listeners) {
    listener(state);
  }
}

function stableDigest({ health, info, peers, discovered, debug, transfers }) {
  const stableDiscovered = Array.isArray(discovered)
    ? discovered.map(({ last_seen_epoch_s: _, ...rest }) => rest)
    : discovered;
  // Only the fields the pages read: counters, recent events and modifier
  // state change every poll and would re-render for nothing.
  const platform = debug?.platform;
  const stableDebug = debug
    ? {
        active_connection_ids: debug.active_connection_ids,
        input_recovery_active: debug.input_recovery_active,
        platform: platform && {
          input_desktop_is_default: platform.input_desktop_is_default,
          capture_thread_running: platform.capture_thread_running,
          block_mouse: platform.block_mouse,
          block_keyboard: platform.block_keyboard
        }
      }
    : debug;
  return JSON.stringify({
    health,
    info,
    peers,
    discovered: stableDiscovered,
    debug: stableDebug,
    transfers
  });
}

export async function refreshNow({ forceNotify = false } = {}) {
  const seq = ++requestSeq;
  pendingForceNotify = pendingForceNotify || forceNotify;
  try {
    const health = await invoke("get_runtime_health");
    if (seq !== requestSeq) return state;

    state.health = health;
    state.error = null;

    if (health && !health.agentOk) {
      const digest = JSON.stringify({ health });
      if (pendingForceNotify || digest !== lastDigest) {
        pendingForceNotify = false;
        lastDigest = digest;
        notify();
      }
      return state;
    }

    const needDiscovered = ["dashboard", "pairing", "devices", "layout"].includes(activeRoute);
    const needDebug = ["dashboard", "devices", "layout", "settings"].includes(activeRoute);
    const needTransfers = activeRoute === "dashboard";

    const [info, peers, discovered, debug, transfers] = await Promise.all([
      invoke("get_info"),
      invoke("get_peers"),
      needDiscovered ? invoke("get_discovered") : Promise.resolve(state.discovered),
      needDebug ? invoke("get_input_debug") : Promise.resolve(state.debug),
      needTransfers ? invoke("get_transfer_activity") : Promise.resolve(state.transfers)
    ]);
    if (seq !== requestSeq) return state;

    state.info = info;
    state.peers = peers;
    state.discovered = discovered;
    state.debug = debug;
    state.transfers = transfers;

    const digest = stableDigest(state);
    if (pendingForceNotify || digest !== lastDigest) {
      pendingForceNotify = false;
      lastDigest = digest;
      notify();
    }
  } catch (error) {
    if (seq !== requestSeq) return state;
    state.error = error;
    // The next good snapshot may equal the last one; it must still notify
    // so the error UI clears.
    lastDigest = "";
    pendingForceNotify = false;
    console.error(error);
    notify();
  }
  return state;
}

export function startPolling() {
  if (timer) return;
  refreshNow({ forceNotify: true });
  timer = setInterval(() => {
    refreshNow();
  }, POLL_INTERVAL_MS);
}
