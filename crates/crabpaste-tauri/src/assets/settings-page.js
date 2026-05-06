(() => {
  const { $, initShell, invoke, loadSidebarDeviceName } = window.CrabpasteUI;
  let allowImages = true;

  initShell({ activePage: "settings", footer: "running" });

  async function loadSettings() {
    try {
      const info = await invoke("get_info");
      $("device-name").value = info.device.device_name;
      $("poll-ms").value = info.poll_interval_ms;
      $("bind-addr").textContent = info.bind_addr;
      $("device-id").textContent = info.device.device_id;
      allowImages = info.device.supports_images;
      updateImagesToggle();
    } catch (error) {
      console.error(error);
    }
  }

  function updateImagesToggle() {
    const toggle = $("images-toggle");
    const thumb = $("images-thumb");
    toggle.className = `relative inline-flex h-6 w-11 items-center rounded-full transition-colors focus:outline-none ${allowImages ? "bg-primary-container" : "bg-surface-container-highest"}`;
    thumb.className = `inline-block h-4 w-4 transform rounded-full bg-white transition-transform ${allowImages ? "translate-x-6" : "translate-x-1"}`;
  }

  function toggleImages() {
    allowImages = !allowImages;
    updateImagesToggle();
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
      await invoke("update_preferences", { deviceName: name, pollIntervalMs: pollMs, allowImages });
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
  $("save-settings").addEventListener("click", saveSettings);

  loadSettings();
})();
