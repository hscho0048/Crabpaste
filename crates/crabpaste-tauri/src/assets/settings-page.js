(() => {
  const { $, initShell, invoke, loadSidebarDeviceName } = window.CrabpasteUI;
  let allowImages = true;
  const shareSettings = {
    shareClipboard: true,
    shareKeyboard: false,
    shareMouse: false,
    pauseAll: false
  };

  initShell({ activePage: "settings", footer: "running" });

  async function loadSettings() {
    try {
      const info = await invoke("get_info");
      $("device-name").value = info.device.device_name;
      $("poll-ms").value = info.poll_interval_ms;
      $("bind-addr").textContent = info.bind_addr;
      $("device-id").textContent = info.device.device_id;
      allowImages = info.device.supports_images;
      const savedShareSettings = info.share_settings ?? {};
      shareSettings.shareClipboard = savedShareSettings.share_clipboard ?? true;
      shareSettings.shareKeyboard = savedShareSettings.share_keyboard ?? false;
      shareSettings.shareMouse = savedShareSettings.share_mouse ?? false;
      shareSettings.pauseAll = savedShareSettings.pause_all ?? false;
      updateToggles();
    } catch (error) {
      console.error(error);
    }
  }

  function updateToggle(id, enabled) {
    const toggle = $(`${id}-toggle`);
    const thumb = $(`${id}-thumb`);
    toggle.className = `relative inline-flex h-6 w-11 items-center rounded-full transition-colors focus:outline-none ${enabled ? "bg-primary-container" : "bg-surface-container-highest"}`;
    thumb.className = `inline-block h-4 w-4 transform rounded-full bg-white transition-transform ${enabled ? "translate-x-6" : "translate-x-1"}`;
  }

  function updateToggles() {
    updateToggle("images", allowImages);
    updateToggle("clipboard", shareSettings.shareClipboard);
    updateToggle("keyboard", shareSettings.shareKeyboard);
    updateToggle("mouse", shareSettings.shareMouse);
    updateToggle("pause", shareSettings.pauseAll);
  }

  function toggleImages() {
    allowImages = !allowImages;
    updateToggles();
  }

  function toggleShareSetting(key) {
    shareSettings[key] = !shareSettings[key];
    updateToggles();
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
          ...shareSettings
        }
      });
      await loadSidebarDeviceName();
      status.textContent = "Saved!";
      setTimeout(() => {
        status.textContent = "";
      }, 2000);
    } catch (error) {
      status.textContent = `Failed: ${error}`;
    }
  }

  $("images-toggle").addEventListener("click", toggleImages);
  $("clipboard-toggle").addEventListener("click", () => toggleShareSetting("shareClipboard"));
  $("keyboard-toggle").addEventListener("click", () => toggleShareSetting("shareKeyboard"));
  $("mouse-toggle").addEventListener("click", () => toggleShareSetting("shareMouse"));
  $("pause-toggle").addEventListener("click", () => toggleShareSetting("pauseAll"));
  $("save-settings").addEventListener("click", saveSettings);

  loadSettings();
})();
