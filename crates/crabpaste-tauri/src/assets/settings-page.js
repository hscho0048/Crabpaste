(() => {
  const {
    $,
    channelPill,
    controlLabel,
    effectiveInputMode,
    escapeHtml,
    initShell,
    inputModeLabel,
    invoke,
    loadShellStatus,
    normalizeInputMode,
    readLanguage,
    renderToggle,
    setLanguage,
    setToggle,
    shareSettings,
    t
  } = window.CrabpasteUI;

  let allowImages = true;
  const sharing = {
    pauseAll: false,
    shareClipboard: true,
    shareKeyboard: false,
    shareMouse: false,
    inputMode: "full"
  };
  let dirty = false;

  initShell({ activePage: "settings" });

  async function loadSettings({ force = false } = {}) {
    if (dirty && !force) return;

    try {
      const [info, debug] = await Promise.all([invoke("get_info"), invoke("get_input_debug")]);
      $("device-name").value = info.device.device_name;
      $("poll-ms").value = info.poll_interval_ms;
      $("bind-addr").textContent = info.bind_addr;
      $("device-id").textContent = info.device.device_id;
      $("control-state").textContent = controlLabel(info.control_status);
      $("app-language").value = readLanguage();
      allowImages = info.device.supports_images;
      Object.assign(sharing, shareSettings(info.share_settings));
      renderToggles();
      renderSummary();
      renderRecovery(debug);
    } catch (error) {
      console.error(error);
      $("save-status").textContent = t("common.failed", { error: "load settings" });
    }
  }

  function renderRecovery(debug) {
    const platform = debug?.platform ?? {};
    const recovery = $("recovery-pill");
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
    $("sharing-toggles").innerHTML = [
      row("pauseAll", t("settings.pauseAll"), sharing.pauseAll),
      row("shareClipboard", t("common.clipboard"), sharing.shareClipboard),
      modeRow(),
      row("allowImages", t("settings.images"), allowImages)
    ].join("");
  }

  function row(key, label, enabled) {
    return `
      <div class="toggle-row">
        <div>
          <p class="toggle-title">${escapeHtml(label)}</p>
          <p class="toggle-copy">${copyFor(key)}</p>
        </div>
        ${renderToggle(`setting-${key}`, enabled)}
      </div>`;
  }

  function copyFor(key) {
    const copy = {
      pauseAll: t("settings.pauseAllCopy"),
      shareClipboard: t("settings.clipboardCopy"),
      allowImages: t("settings.allowImagesCopy")
    };
    return copy[key];
  }

  function modeRow() {
    return `
      <div class="toggle-row mode-row">
        <div>
          <p class="toggle-title">${escapeHtml(t("common.input"))}</p>
          <p class="toggle-copy">${escapeHtml(inputModeLabel(effectiveInputMode(sharing)))}</p>
        </div>
        <div class="mode-select" role="group" aria-label="${escapeHtml(t("common.input"))}">
          ${modeButton("off")}
          ${modeButton("full")}
          ${modeButton("keyboard_only")}
          ${modeButton("mouse_only")}
        </div>
      </div>`;
  }

  function modeButton(mode) {
    const active = effectiveInputMode(sharing) === mode;
    return `
      <button
        type="button"
        class="mode-option ${active ? "active" : ""}"
        data-input-mode="${mode}"
        aria-pressed="${active ? "true" : "false"}">
        ${escapeHtml(inputModeLabel(mode))}
      </button>`;
  }

  function renderSummary() {
    const mode = effectiveInputMode(sharing);
    $("channel-summary").innerHTML = [
      channelPill(t("common.clipboard"), sharing.shareClipboard),
      `<span class="channel ${mode === "off" ? "" : "on"}">${escapeHtml(t("common.input"))} ${escapeHtml(inputModeLabel(mode))}</span>`,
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
      await loadShellStatus();
    } catch (error) {
      $("save-status").textContent = t("common.failed", { error });
      await loadSettings({ force: true });
    }
  }

  async function saveSettings() {
    const name = $("device-name").value.trim();
    const pollMs = parseInt($("poll-ms").value, 10);
    const status = $("save-status");

    if (!name) {
      status.textContent = t("settings.emptyDeviceName");
      return;
    }

    if (Number.isNaN(pollMs) || pollMs < 100) {
      status.textContent = t("settings.pollInvalid");
      return;
    }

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
      await Promise.all([loadSettings({ force: true }), loadShellStatus()]);
    } catch (error) {
      status.textContent = t("common.failed", { error });
    }
  }

  async function returnLocal() {
    try {
      await invoke("return_control_to_local");
      await Promise.all([loadSettings(), loadShellStatus()]);
    } catch (error) {
      $("save-status").textContent = t("common.failed", { error });
    }
  }

  function changeLanguage() {
    setLanguage($("app-language").value);
    $("app-language").value = readLanguage();
    renderToggles();
    renderSummary();
    loadSettings({ force: true });
  }

  document.addEventListener("click", (event) => {
    const mode = event.target.closest("[data-input-mode]");
    if (mode) {
      setInputMode(mode.dataset.inputMode);
      return;
    }

    const toggle = event.target.closest(".toggle[id^='setting-']");
    if (toggle) toggleSetting(toggle);
  });
  ["device-name", "poll-ms"].forEach((id) => {
    $(id).addEventListener("input", () => {
      dirty = true;
    });
  });

  $("save-settings").addEventListener("click", saveSettings);
  $("return-local").addEventListener("click", returnLocal);
  $("app-language").addEventListener("change", changeLanguage);
  document.addEventListener("crabpaste:language-changed", () => {
    $("app-language").value = readLanguage();
    renderToggles();
    renderSummary();
  });

  loadSettings({ force: true });
  setInterval(loadSettings, 3000);
})();
