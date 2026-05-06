(() => {
  const {
    $,
    channelPill,
    controlLabel,
    escapeHtml,
    initShell,
    invoke,
    loadShellStatus,
    renderToggle,
    setToggle,
    shareSettings
  } = window.CrabpasteUI;

  let allowImages = true;
  const sharing = {
    pauseAll: false,
    shareClipboard: true,
    shareKeyboard: false,
    shareMouse: false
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
      row("shareKeyboard", "Keyboard", sharing.shareKeyboard),
      row("shareMouse", "Mouse", sharing.shareMouse),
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
      shareKeyboard: "Key down and key up events.",
      shareMouse: "Mouse movement, buttons, and wheel.",
      allowImages: "PNG clipboard images."
    };
    return copy[key];
  }

  function renderSummary() {
    $("channel-summary").innerHTML = [
      channelPill("Clipboard", sharing.shareClipboard),
      channelPill("Keyboard", sharing.shareKeyboard),
      channelPill("Mouse", sharing.shareMouse),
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

  async function saveToggleSetting(key) {
    const update = {};
    if (key === "allowImages") {
      update.allowImages = allowImages;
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
