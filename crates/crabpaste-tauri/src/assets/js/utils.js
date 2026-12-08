import { t } from "./i18n.js";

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

export function shareSettings(raw) {
  const settings = raw ?? {};
  return {
    shareClipboard: settings.share_clipboard ?? true,
    shareKeyboard: settings.share_keyboard ?? false,
    shareMouse: settings.share_mouse ?? false,
    inputMode: normalizeInputMode(settings.input_mode ?? "full"),
    pauseAll: settings.pause_all ?? false
  };
}

export function normalizeInputMode(mode) {
  return ["off", "full", "keyboard_only", "mouse_only"].includes(mode) ? mode : "full";
}

export function inputModeLabel(mode) {
  return t(`input.${normalizeInputMode(mode)}`);
}

function keyboardEnabled(settings) {
  const mode = normalizeInputMode(settings?.inputMode);
  return Boolean(settings?.shareKeyboard) && (mode === "full" || mode === "keyboard_only");
}

function mouseEnabled(settings) {
  const mode = normalizeInputMode(settings?.inputMode);
  return Boolean(settings?.shareMouse) && (mode === "full" || mode === "mouse_only");
}

export function effectiveInputMode(settings) {
  const keyboard = keyboardEnabled(settings);
  const mouse = mouseEnabled(settings);
  if (keyboard && mouse) return "full";
  if (keyboard) return "keyboard_only";
  if (mouse) return "mouse_only";
  return "off";
}

export function isRemoteControl(controlStatus) {
  return controlStatus?.state?.state === "remote";
}

export function controlLabel(controlStatus) {
  if (isRemoteControl(controlStatus)) {
    return controlStatus?.active_client_name
      ? t("control.remoteNamed", { name: controlStatus.active_client_name })
      : t("control.remote");
  }
  return t("common.local");
}

export function discoveredAddress(device) {
  const host = preferredAddress(device.addresses) || device.host;
  return formatHostPort(host, device.port);
}

function preferredAddress(addresses = []) {
  const usable = addresses.filter((address) => {
    const normalized = String(address ?? "").toLowerCase();
    return normalized &&
      !normalized.startsWith("fe80:") &&
      !normalized.startsWith("169.254.") &&
      normalized !== "127.0.0.1" &&
      normalized !== "::1";
  });
  return usable.sort((a, b) => addressScore(a) - addressScore(b))[0] || "";
}

function addressScore(address) {
  const normalized = String(address ?? "").toLowerCase();
  const parts = normalized.split(".").map((part) => Number.parseInt(part, 10));
  const isIpv4 = parts.length === 4 && parts.every((part) => Number.isInteger(part));
  if (!isIpv4) return 100;
  let score = 0;
  if (normalized === "192.168.137.1") score += 50;
  if (parts[3] === 1 || parts[3] === 254) score += 20;
  return score;
}

function formatHostPort(host, port) {
  const normalized = String(host ?? "").replace(/^[[(]/, "").replace(/[\])]$/, "");
  if (normalized.includes(":") && !normalized.startsWith("[")) {
    return `[${normalized}]:${port}`;
  }
  return `${normalized}:${port}`;
}

export function localShareAddress(info) {
  if (!info?.device) return "";
  const rawBind = String(info.bind_addr ?? "");
  let bindHost = "";
  if (rawBind.startsWith("[")) {
    const end = rawBind.indexOf("]");
    bindHost = end > 1 ? rawBind.slice(1, end) : "";
  } else {
    const lastColon = rawBind.lastIndexOf(":");
    bindHost = lastColon > 0 ? rawBind.slice(0, lastColon) : rawBind;
  }
  const usableBind =
    bindHost && bindHost !== "0.0.0.0" && bindHost !== "::" ? bindHost : "";
  const host = info.device.advertised_address || usableBind || "127.0.0.1";
  return formatHostPort(host, info.device.listen_port);
}

export function formatCode(code) {
  return String(code ?? "").replace(/(\d{3})(\d{3})/, "$1 $2");
}

export function formatBytes(bytes) {
  const value = Number(bytes) || 0;
  if (value < 1024) return `${value} B`;
  if (value < 1024 * 1024) return `${(value / 1024).toFixed(1)} KB`;
  if (value < 1024 * 1024 * 1024) return `${(value / (1024 * 1024)).toFixed(1)} MB`;
  return `${(value / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}
