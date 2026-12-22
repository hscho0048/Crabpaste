import { hasText, t } from "./i18n.js";

export function $(id) {
  return document.getElementById(id);
}

export function escapeHtml(value) {
  return String(value ?? "").replace(/[&<>"']/g, (char) => ({
    "&": "&amp;",
    "<": "&lt;",
    ">": "&gt;",
    "\"": "&quot;",
    "'": "&#39;"
  })[char]);
}

/** Text of `key`, ready to go into HTML. */
export function h(key, values) {
  return escapeHtml(t(key, values));
}

const rendered = new WeakMap();

/** Replaces the content only when it changed, so focus and hover survive. */
export function setHtml(element, html) {
  if (!element || rendered.get(element) === html) return;
  rendered.set(element, html);
  element.innerHTML = html;
}

let toastTimer = null;

export function showToast(message, isError = false) {
  const toast = $("toast");
  toast.textContent = message;
  toast.className = `toast visible${isError ? " error" : ""}`;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => toast.classList.remove("visible"), 4000);
}

/** Runs an action and tells the user when it fails. Resolves to undefined then. */
export async function attempt(action) {
  try {
    return await action();
  } catch (error) {
    showToast(explain(error), true);
    return undefined;
  }
}

/** Known failures in plain words, anything else as reported. */
export function explain(error) {
  const text = String(error?.message ?? error ?? "");
  const known = [
    [/pairing code is invalid|401/i, "error.badCode"],
    [/older version/i, "error.outdated"],
    [/failed to reach remote agent/i, "error.unreachable"],
    [/expected HOST:PORT|not a reachable LAN/i, "error.badAddress"],
    [/is not connected/i, "error.notConnected"],
    [/acknowledgement/i, "error.noAnswer"],
    [/mouse sharing is disabled/i, "error.mouseOff"],
    [/recovery cooldown/i, "error.recovering"]
  ].find(([pattern]) => pattern.test(text));
  return known ? t(known[1]) : t("error.other", { error: text });
}

export function transferProblem(detail) {
  const key = `transfer.problem.${detail}`;
  return hasText(key) ? t(key) : detail || t("transfer.failed");
}

export function formatBytes(bytes) {
  const units = ["B", "KB", "MB", "GB"];
  let value = Number(bytes) || 0;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${unit === 0 || value >= 100 ? Math.round(value) : value.toFixed(1)} ${units[unit]}`;
}

/** Address other machines reach this one at. */
export function ownAddress(snapshot) {
  const host = snapshot.device.advertised_address || snapshot.bind_addr.replace(/:\d+$/, "");
  return hostPort(host, snapshot.device.listen_port);
}

export function discoveredAddress(device) {
  const usable = (device.addresses ?? []).filter((address) => !/^(fe80:|169\.254\.|127\.|::1$)/i.test(address));
  // Typical router and hotspot addresses last, IPv6 after IPv4.
  const rank = (address) => (address.includes(":") ? 100 : 0) + (/\.(1|254)$/.test(address) ? 20 : 0);
  usable.sort((a, b) => rank(a) - rank(b));
  return hostPort(usable[0] ?? device.host, device.port);
}

function hostPort(host, port) {
  const bare = String(host ?? "").replace(/^\[|\]$/g, "");
  return bare.includes(":") ? `[${bare}]:${port}` : `${bare}:${port}`;
}

export function deviceName(snapshot, deviceId) {
  if (deviceId === snapshot.device.device_id) return snapshot.device.device_name;
  return snapshot.peers.find((peer) => peer.device_id === deviceId)?.device_name ?? "";
}

/** What is actually shared: the stored mode can switch channels off too. */
export function channels(settings) {
  const mode = settings.input_mode;
  return {
    mouse: settings.share_mouse && (mode === "full" || mode === "mouse_only"),
    keyboard: settings.share_keyboard && (mode === "full" || mode === "keyboard_only"),
    clipboard: settings.share_clipboard
  };
}

export function toggle(id, label, on, hint = "") {
  return `
    <label class="setting" for="${id}">
      <span class="setting-text"><span>${escapeHtml(label)}</span>${hint ? `<small>${escapeHtml(hint)}</small>` : ""}</span>
      <input id="${id}" class="switch" type="checkbox" role="switch" ${on ? "checked" : ""}/>
    </label>`;
}

const icon = (path, extra = "") => `<svg viewBox="0 0 24 24" aria-hidden="true" ${extra}>${path}</svg>`;

export const icons = {
  cursor: icon('<path d="M5 3l14 8.2-6.1 1.5L9.6 18z"/>', 'class="icon solid"'),
  keyboard: icon('<rect x="2.5" y="6" width="19" height="12" rx="2.5"/><path d="M6.5 10h.01M10 10h.01M14 10h.01M17.5 10h.01M8 14h8"/>', 'class="icon"'),
  file: icon('<path d="M6 3h8l4 4v14H6z"/><path d="M14 3v4h4"/>', 'class="icon"'),
  down: icon('<path d="M12 4v13M6.5 11.5L12 17l5.5-5.5M5 21h14"/>', 'class="icon"'),
  up: icon('<path d="M12 17V4M6.5 9.5L12 4l5.5 5.5M5 21h14"/>', 'class="icon"')
};
