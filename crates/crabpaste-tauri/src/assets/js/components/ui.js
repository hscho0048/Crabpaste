import { invoke, showToast } from "../api.js";
import { t } from "../i18n.js";
import { refreshNow } from "../store.js";
import { $, escapeHtml, formatCode, inputModeLabel } from "../utils.js";

export function statusPill(label, tone = "info") {
  return `<span class="pill ${tone}">${escapeHtml(label)}</span>`;
}

export function channelPill(label, enabled) {
  return `<span class="channel ${enabled ? "on" : ""}">${escapeHtml(label)} ${enabled ? t("common.on") : t("common.off")}</span>`;
}

export function inputChannelChip(mode) {
  return `<span class="channel ${mode === "off" ? "" : "on"}">${escapeHtml(t("common.input"))} ${escapeHtml(inputModeLabel(mode))}</span>`;
}

export function emptyState(message) {
  return `<div class="empty-state">${escapeHtml(message)}</div>`;
}

export function renderDeviceCard({ name, meta, offline = false, actionsHtml = "", footerHtml = "", extraAttrs = "" }) {
  return `
    <article class="device-card${offline ? " offline" : ""}" ${extraAttrs}>
      <div class="device-row">
        <div class="device-main">
          <span class="device-icon" aria-hidden="true"></span>
          <div style="min-width:0;">
            <h3 class="device-name truncate">${escapeHtml(name)}</h3>
            <p class="device-meta">${escapeHtml(meta)}</p>
          </div>
        </div>
        <div class="button-row">${actionsHtml}</div>
      </div>
      ${footerHtml}
    </article>`;
}

export function renderToggle(id, enabled) {
  return `
    <button id="${id}" class="toggle ${enabled ? "on" : ""}" aria-pressed="${enabled ? "true" : "false"}">
      <span class="toggle-knob"></span>
    </button>`;
}

export function setToggle(id, enabled) {
  const toggle = $(id);
  if (!toggle) return;
  toggle.classList.toggle("on", Boolean(enabled));
  toggle.setAttribute("aria-pressed", String(Boolean(enabled)));
}

let activeCode = null;
let countdownTimer = null;
const copyResetTimers = new WeakMap();

export function syncPairingCodeDisplay() {
  if (!activeCode) return;
  const remaining = activeCode.expiresAt - Math.floor(Date.now() / 1000);
  const expired = remaining <= 0;
  if (expired && countdownTimer) {
    clearInterval(countdownTimer);
    countdownTimer = null;
  }

  const textEl = $("pair-code-text");
  const expiryEl = $("pair-code-expiry");
  if (!textEl || !expiryEl) return;
  textEl.textContent = formatCode(activeCode.code);
  if (expired) {
    expiryEl.textContent = t("pairing.expired");
    return;
  }
  const minutes = String(Math.floor(remaining / 60)).padStart(2, "0");
  const seconds = String(remaining % 60).padStart(2, "0");
  expiryEl.textContent = `${minutes}:${seconds}`;
}

export async function generatePairCode(buttonEl = $("generate-code")) {
  if (buttonEl) buttonEl.disabled = true;
  try {
    const response = await invoke("generate_pair_code", { ttlSecs: 300 });
    activeCode = { code: response.code, expiresAt: response.expires_at_epoch_s };
    syncPairingCodeDisplay();
    if (countdownTimer) clearInterval(countdownTimer);
    countdownTimer = setInterval(syncPairingCodeDisplay, 1000);
  } catch (error) {
    const expiryEl = $("pair-code-expiry");
    if (expiryEl) expiryEl.textContent = t("common.failed", { error });
  } finally {
    if (buttonEl && buttonEl.isConnected) buttonEl.disabled = false;
  }
}

export async function copyAddressToClipboard(address, buttonEl, fallbackEl = null) {
  if (!address) return;
  try {
    if (!navigator.clipboard) throw new Error("clipboard unavailable");
    await navigator.clipboard.writeText(address);
    if (buttonEl && buttonEl.isConnected) {
      const prevTimer = copyResetTimers.get(buttonEl);
      if (prevTimer) clearTimeout(prevTimer);
      buttonEl.textContent = t("common.copied");
      const nextTimer = setTimeout(() => {
        copyResetTimers.delete(buttonEl);
        if (buttonEl.isConnected) buttonEl.textContent = t("common.copy");
      }, 1200);
      copyResetTimers.set(buttonEl, nextTimer);
    }
  } catch {
    if (fallbackEl && fallbackEl.isConnected) {
      fallbackEl.textContent = t("common.copyFailed");
    } else if (buttonEl && buttonEl.isConnected) {
      buttonEl.textContent = t("common.copyFailed");
    }
  }
}

export async function setControlTarget(deviceId) {
  try {
    await invoke("set_control_target", { deviceId });
    await refreshNow({ forceNotify: true });
  } catch (error) {
    showToast(t("common.failed", { error }), "danger");
  }
}

export async function returnControlToLocal() {
  try {
    await invoke("return_control_to_local");
    await refreshNow({ forceNotify: true });
  } catch (error) {
    showToast(t("common.failed", { error }), "danger");
  }
}
