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
    shareSettings,
    statusPill
  } = window.CrabpasteUI;

  initShell({ activePage: "dashboard" });

  async function refreshDashboard() {
    try {
      const [info, peers, discovered] = await Promise.all([
        invoke("get_info"),
        invoke("get_peers"),
        invoke("get_discovered")
      ]);
      renderInfo(info, peers, discovered);
    } catch (error) {
      console.error(error);
      $("connected-devices").innerHTML = `<div class="empty-state">Failed to load dashboard.</div>`;
    }
  }

  function renderInfo(info, peers, discovered) {
    const sharing = shareSettings(info.share_settings);
    const mode = effectiveInputMode(sharing);
    const enabledCount = [sharing.shareClipboard, mode !== "off"].filter(Boolean).length;
    const control = controlLabel(info.control_status);

    $("dashboard-device").textContent = `${info.device.device_name} - ${info.bind_addr}`;
    $("tile-control").textContent = control === "Local" ? "Local" : "Remote";
    $("tile-control-note").textContent = control === "Local" ? "Host input stays here" : control;
    $("tile-paired").textContent = peers.length;
    $("tile-paired-note").textContent = peers.length === 1 ? "Trusted device" : "Trusted devices";
    $("tile-nearby").textContent = discovered.length;
    $("tile-sharing").textContent = sharing.pauseAll ? "Paused" : `${enabledCount}/2`;
    $("tile-sharing-note").textContent = sharing.pauseAll ? "All channels stopped" : inputModeLabel(mode);
    $("recovery-status").textContent = control === "Local"
      ? "Local control is available from this device."
      : "Remote control is active.";

    renderSharingSummary(sharing);
    renderConnectedDevices(peers, info, sharing);
  }

  function renderSharingSummary(sharing) {
    const mode = effectiveInputMode(sharing);
    $("sharing-summary").innerHTML = [
      channelPill("Clipboard", sharing.shareClipboard),
      `<span class="channel ${mode === "off" ? "" : "on"}">Input ${escapeHtml(inputModeLabel(mode))}</span>`,
      channelPill("Paused", sharing.pauseAll)
    ].join("");
  }

  function renderConnectedDevices(peers, info, globalSharing) {
    const container = $("connected-devices");
    if (peers.length === 0) {
      container.innerHTML = `<div class="empty-state">No paired devices yet.</div>`;
      return;
    }

    const layouts = info.screen_layouts ?? [];
    container.innerHTML = peers.map((peer) => {
      const deviceId = String(peer.device_id ?? "");
      const layout = layouts.find((item) => item.device_id === deviceId);
      const paused = globalSharing.pauseAll;
      const mode = effectiveInputMode(globalSharing);
      return `
        <article class="device-card">
          <div class="device-row">
            <div class="device-main">
              <span class="device-icon" aria-hidden="true"></span>
              <div>
                <h3 class="device-name">${escapeHtml(peer.device_name)}</h3>
                <p class="device-meta">${escapeHtml(layout?.position ?? "unplaced")} - port ${escapeHtml(peer.port)}</p>
              </div>
            </div>
            <div class="button-row">
              ${statusPill(paused ? "Paused" : "Trusted", paused ? "warn" : "good")}
              <button data-control-target="${escapeHtml(deviceId)}" class="button primary">Control</button>
            </div>
          </div>
          <div class="channel-list">
            ${channelPill("Clipboard", globalSharing.shareClipboard)}
            <span class="channel ${mode === "off" ? "" : "on"}">Input ${escapeHtml(inputModeLabel(mode))}</span>
          </div>
        </article>`;
    }).join("");
  }

  async function returnLocal() {
    try {
      await invoke("return_control_to_local");
      await Promise.all([refreshDashboard(), loadShellStatus()]);
    } catch (error) {
      alert(`Failed: ${error}`);
    }
  }

  async function setControlTarget(deviceId) {
    try {
      await invoke("set_control_target", { deviceId });
      await Promise.all([refreshDashboard(), loadShellStatus()]);
    } catch (error) {
      alert(`Failed: ${error}`);
    }
  }

  document.addEventListener("click", async (event) => {
    const target = event.target.closest("[data-control-target]");
    if (target) {
      setControlTarget(target.dataset.controlTarget);
    }
  });

  $("return-local").addEventListener("click", returnLocal);
  refreshDashboard();
  setInterval(refreshDashboard, 3000);
})();
