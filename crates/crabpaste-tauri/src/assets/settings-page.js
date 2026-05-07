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
    renderToggle,
    setToggle,
    shareSettings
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
      const info = await invoke("get_info");
      $("device-name").value = info.device.device_name;
      $("poll-ms").value = info.poll_interval_ms;
      $("bind-addr").textContent = info.bind_addr;
      $("device-id").textContent = info.device.device_id;
      $("control-state").textContent = controlLabel(info.control_status);
      allowImages = info.device.supports_images;
      Object.assign(sharing, shareSettings(info.share_settings));
      renderToggles();
      renderSummary();
    } catch (error) {
      console.error(error);
      $("save-status").textContent = "Failed to load settings.";
    }
  }

  function renderToggles() {
    $("sharing-toggles").innerHTML = [
      row("pauseAll", "Pause all", sharing.pauseAll),
      row("shareClipboard", "Clipboard", sharing.shareClipboard),
      modeRow(),
      row("allowImages", "Clipboard images", allowImages)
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
      pauseAll: "Immediately stops sharing and releases remote control.",
      shareClipboard: "Text and image clipboard events.",
      allowImages: "PNG clipboard images."
    };
    return copy[key];
  }

  function modeRow() {
    return `
      <div class="toggle-row mode-row">
        <div>
          <p class="toggle-title">Input mode</p>
          <p class="toggle-copy">${escapeHtml(inputModeLabel(effectiveInputMode(sharing)))}</p>
        </div>
        <div class="mode-select" role="group" aria-label="Input mode">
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
      channelPill("Clipboard", sharing.shareClipboard),
      `<span class="channel ${mode === "off" ? "" : "on"}">Input ${escapeHtml(inputModeLabel(mode))}</span>`,
      channelPill("Images", allowImages),
      channelPill("Paused", sharing.pauseAll)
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

    $("save-status").textContent = "Applying...";
    try {
      await invoke("update_preferences", { update });
      $("save-status").textContent = "Applied.";
      await loadShellStatus();
    } catch (error) {
      $("save-status").textContent = `Failed: ${error}`;
      await loadSettings({ force: true });
    }
  }

  async function saveSettings() {
    const name = $("device-name").value.trim();
    const pollMs = parseInt($("poll-ms").value, 10);
    const status = $("save-status");

    if (!name) {
      status.textContent = "Device name cannot be empty.";
      return;
    }

    if (Number.isNaN(pollMs) || pollMs < 100) {
      status.textContent = "Poll interval must be at least 100ms.";
      return;
    }

    status.textContent = "Saving...";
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
      status.textContent = "Saved.";
      await Promise.all([loadSettings({ force: true }), loadShellStatus()]);
    } catch (error) {
      status.textContent = `Failed: ${error}`;
    }
  }

  async function returnLocal() {
    try {
      await invoke("return_control_to_local");
      await Promise.all([loadSettings(), loadShellStatus()]);
    } catch (error) {
      $("save-status").textContent = `Failed: ${error}`;
    }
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

  loadSettings({ force: true });
  setInterval(loadSettings, 3000);
})();
