import { invoke } from "../api.js";
import {
  channelPill,
  inputChannelChip,
  renderToggle,
  returnControlToLocal,
  setToggle
} from "../components/ui.js";
import { readLanguage, setLanguage, t } from "../i18n.js";
import { getSnapshot, refreshNow } from "../store.js";
import {
  $,
  controlLabel,
  effectiveInputMode,
  escapeHtml,
  inputModeLabel,
  normalizeInputMode,
  shareSettings
} from "../utils.js";

let allowImages = true;
const sharing = {
  pauseAll: false,
  shareClipboard: true,
  shareKeyboard: false,
  shareMouse: false,
  inputMode: "full"
};
let dirty = false;
// True between the slider's first `input` and its `change` (mid-drag).
let mouseSpeedDragging = false;
let clickHandler = null;

export function mount(container) {
  dirty = false;
  container.innerHTML = `
    <div class="page-header">
      <div>
        <h1 class="page-title" data-i18n="nav.sharing">Sharing</h1>
        <p class="page-meta" data-i18n="settings.pageMeta">Global sharing channels and local device identity.</p>
      </div>
      <div class="button-row">
        <button id="return-local" class="button" data-i18n="common.returnLocal">Return local</button>
        <button id="save-settings" class="button primary" data-i18n="common.save">Save</button>
      </div>
    </div>

    <div class="split">
      <section>
        <h2 class="section-heading" data-i18n="settings.channels">Channels</h2>
        <div class="tool-panel panel-toggles">
          <div id="sharing-toggles"></div>
        </div>

        <section class="section">
          <h2 class="section-heading" data-i18n="settings.behavior">Behavior</h2>
          <div class="tool-panel panel-padded-lg">
            <div class="toggle-row flush-top">
              <div>
                <p class="toggle-title" data-i18n="settings.appLanguage">App language</p>
                <p class="toggle-copy" data-i18n="settings.languageCopy">Controls the app UI language on this PC.</p>
              </div>
              <select id="app-language" class="input" style="max-width: 180px;">
                <option value="en">English</option>
                <option value="ko">한국어</option>
              </select>
            </div>
            <div class="toggle-row">
              <div>
                <p class="toggle-title" data-i18n="dashboard.recovery">Recovery</p>
                <p class="toggle-copy" data-i18n="settings.recoveryCopy">Secure desktop interruptions return control to this PC.</p>
              </div>
              <span id="recovery-pill" class="pill info">${t("settings.ready")}</span>
            </div>
          </div>
        </section>

        <section class="section">
          <h2 class="section-heading" data-i18n="settings.device">Device</h2>
          <div class="tool-panel panel-padded-lg">
            <div class="grid two">
              <div class="field">
                <label for="device-name" data-i18n="settings.deviceName">Device name</label>
                <input id="device-name" type="text" class="input"/>
              </div>
              <div class="field">
                <label for="poll-ms" data-i18n="settings.pollInterval">Clipboard poll interval</label>
                <input id="poll-ms" type="number" min="100" step="100" class="input"/>
              </div>
              <div class="field">
                <label for="mouse-speed"><span data-i18n="settings.mouseSpeed">Remote mouse speed</span> <output id="mouse-speed-value" for="mouse-speed">100%</output></label>
                <input id="mouse-speed" type="range" min="25" max="300" step="5" value="100" style="width: 100%;"/>
              </div>
            </div>
          </div>
        </section>
      </section>

      <aside>
        <h2 class="section-heading" data-i18n="settings.status">Status</h2>
        <div class="tool-panel panel-padded-lg">
          <p class="eyebrow" data-i18n="common.control">Control</p>
          <p class="tile-value" id="control-state" style="font-size: 24px;">-</p>
          <div id="channel-summary" class="channel-list"></div>
          <p class="status-line" id="save-status"></p>
        </div>

        <section class="section">
          <h2 class="section-heading" data-i18n="settings.appInfo">App info</h2>
          <div class="tool-panel panel-padded-lg">
            <p class="eyebrow" data-i18n="settings.bindAddress">Listen address</p>
            <p class="mono" id="bind-addr">-</p>
            <p class="eyebrow" style="margin-top: 16px;" data-i18n="settings.deviceId">Device ID</p>
            <p class="mono" id="device-id" style="overflow-wrap: anywhere;">-</p>
          </div>
        </section>
      </aside>
    </div>`;

  clickHandler = (event) => {
    const mode = event.target.closest("[data-input-mode]");
    if (mode) {
      setInputMode(mode.dataset.inputMode);
      return;
    }

    const toggle = event.target.closest(".toggle[id^='setting-']");
    if (toggle) toggleSetting(toggle);
  };
  container.addEventListener("click", clickHandler);

  ["device-name", "poll-ms"].forEach((id) => {
    $(id)?.addEventListener("input", () => {
      dirty = true;
    });
  });

  $("mouse-speed")?.addEventListener("input", () => {
    mouseSpeedDragging = true;
    $("mouse-speed-value").textContent = `${$("mouse-speed").value}%`;
  });
  $("mouse-speed")?.addEventListener("change", saveMouseSpeed);
  $("save-settings")?.addEventListener("click", saveSettings);
  $("return-local")?.addEventListener("click", returnControlToLocal);
  $("app-language")?.addEventListener("change", () => {
    setLanguage($("app-language").value);
  });
}

export function unmount(container) {
  if (clickHandler) {
    container.removeEventListener("click", clickHandler);
    clickHandler = null;
  }
}

export function render(snapshot) {
  if (!snapshot.info || !$("sharing-toggles")) return;

  const { info, debug } = snapshot;
  if (!dirty) {
    $("device-name").value = info.device.device_name;
    $("poll-ms").value = info.poll_interval_ms;
  }
  // Saved on its own, so editing the device name must not stop it from
  // rolling back after a failed save.
  showMouseSpeed(info.mouse_speed_percent ?? 100);
  $("bind-addr").textContent = info.bind_addr;
  $("device-id").textContent = info.device.device_id;
  $("control-state").textContent = controlLabel(info.control_status);
  $("app-language").value = readLanguage();
  allowImages = info.device.supports_images;
  Object.assign(sharing, shareSettings(info.share_settings));

  renderToggles();
  renderSummary();
  renderRecovery(debug);
}

function showMouseSpeed(percent) {
  if (mouseSpeedDragging) return;
  $("mouse-speed").value = percent;
  $("mouse-speed-value").textContent = `${percent}%`;
}

async function saveMouseSpeed() {
  // The slider keeps focus after a drag, so the drag ends here, not on blur.
  mouseSpeedDragging = false;
  const mouseSpeedPercent = parseInt($("mouse-speed").value, 10);
  $("save-status").textContent = t("common.apply");
  try {
    await invoke("update_preferences", { update: { mouseSpeedPercent } });
    $("save-status").textContent = t("common.applied");
    await refreshNow();
  } catch (error) {
    $("save-status").textContent = t("common.failed", { error });
    await refreshNow({ forceNotify: true });
  }
}

function renderRecovery(debug) {
  const platform = debug?.platform ?? {};
  const recovery = $("recovery-pill");
  if (!recovery) return;
  if (debug?.input_recovery_active) {
    recovery.textContent = t("dashboard.recovering");
    recovery.className = "pill warn";
  } else if (!platform.input_desktop_is_default) {
    recovery.textContent = t("common.secureDesktop");
    recovery.className = "pill warn";
  } else {
    recovery.textContent = t("settings.ready");
    recovery.className = "pill good";
  }
}

function renderToggles() {
  const copy = {
    pauseAll: t("settings.pauseAllCopy"),
    shareClipboard: t("settings.clipboardCopy"),
    allowImages: t("settings.allowImagesCopy")
  };
  const row = (key, label, enabled) => `
    <div class="toggle-row">
      <div>
        <p class="toggle-title">${escapeHtml(label)}</p>
        <p class="toggle-copy">${escapeHtml(copy[key])}</p>
      </div>
      ${renderToggle(`setting-${key}`, enabled)}
    </div>`;

  const mode = effectiveInputMode(sharing);
  const modeButton = (candidate) => {
    const active = mode === candidate;
    return `
      <button
        type="button"
        class="segmented-option ${active ? "active" : ""}"
        data-input-mode="${candidate}"
        aria-pressed="${active ? "true" : "false"}">
        ${escapeHtml(inputModeLabel(candidate))}
      </button>`;
  };

  $("sharing-toggles").innerHTML = [
    row("pauseAll", t("settings.pauseAll"), sharing.pauseAll),
    row("shareClipboard", t("common.clipboard"), sharing.shareClipboard),
    `
      <div class="toggle-row mode-row">
        <div>
          <p class="toggle-title">${escapeHtml(t("common.input"))}</p>
          <p class="toggle-copy">${escapeHtml(inputModeLabel(mode))}</p>
        </div>
        <div class="segmented mode-select" role="group" aria-label="${escapeHtml(t("common.input"))}">
          ${modeButton("off")}
          ${modeButton("full")}
          ${modeButton("keyboard_only")}
          ${modeButton("mouse_only")}
        </div>
      </div>`,
    row("allowImages", t("settings.images"), allowImages)
  ].join("");
}

function renderSummary() {
  const mode = effectiveInputMode(sharing);
  $("channel-summary").innerHTML = [
    channelPill(t("common.clipboard"), sharing.shareClipboard),
    inputChannelChip(mode),
    channelPill(t("common.images"), allowImages),
    channelPill(t("common.paused"), sharing.pauseAll)
  ].join("");
}

function toggleSetting(toggle) {
  const key = toggle.id.replace("setting-", "");
  const enabled = toggle.getAttribute("aria-pressed") === "true";
  if (key === "allowImages") {
    allowImages = !enabled;
  } else {
    sharing[key] = !enabled;
  }
  setToggle(toggle.id, !enabled);
  renderSummary();
  saveToggleSetting(key);
}

function setInputMode(mode) {
  sharing.inputMode = normalizeInputMode(mode);
  sharing.shareKeyboard = sharing.inputMode === "full" || sharing.inputMode === "keyboard_only";
  sharing.shareMouse = sharing.inputMode === "full" || sharing.inputMode === "mouse_only";
  renderToggles();
  renderSummary();
  saveToggleSetting("inputMode");
}

async function saveToggleSetting(key) {
  const update = {};
  if (key === "allowImages") {
    update.allowImages = allowImages;
  } else if (key === "inputMode") {
    update.inputMode = sharing.inputMode;
    update.shareKeyboard = sharing.shareKeyboard;
    update.shareMouse = sharing.shareMouse;
  } else {
    update[key] = sharing[key];
  }

  $("save-status").textContent = t("common.apply");
  try {
    await invoke("update_preferences", { update });
    $("save-status").textContent = t("common.applied");
    await refreshNow();
  } catch (error) {
    $("save-status").textContent = t("common.failed", { error });
    await refreshNow({ forceNotify: true });
  }
}

async function saveSettings() {
  if (!getSnapshot().info) return;
  const name = $("device-name").value.trim();
  const pollMs = parseInt($("poll-ms").value, 10);
  const status = $("save-status");
  const saveBtn = $("save-settings");

  if (!name) {
    status.textContent = t("settings.emptyDeviceName");
    return;
  }
  if (Number.isNaN(pollMs) || pollMs < 100) {
    status.textContent = t("settings.pollInvalid");
    return;
  }

  if (saveBtn) saveBtn.disabled = true;
  status.textContent = t("common.saving");
  try {
    await invoke("update_preferences", {
      update: {
        deviceName: name,
        pollIntervalMs: pollMs,
        allowImages,
        ...sharing
      }
    });
    dirty = false;
    status.textContent = t("settings.saved");
    await refreshNow({ forceNotify: true });
  } catch (error) {
    status.textContent = t("common.failed", { error });
  } finally {
    if (saveBtn && saveBtn.isConnected) saveBtn.disabled = false;
  }
}
