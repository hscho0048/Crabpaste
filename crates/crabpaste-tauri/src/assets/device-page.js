(() => {
  const {
    $,
    channelPill,
    effectiveInputMode,
    escapeHtml,
    initShell,
    inputModeLabel,
    invoke,
    loadShellStatus,
    shareSettings,
    statusPill
  } = window.CrabpasteUI;

  let countdownTimer = null;

  initShell({ activePage: "devices", footer: "pair" });

  function discoveredAddress(device) {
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

  async function refreshAll() {
    await Promise.all([loadInfo(), loadPairedDevices(), loadDiscoveredDevices()]);
  }

  async function loadInfo() {
    try {
      const info = await invoke("get_info");
      const host = info.device?.advertised_address || info.bind_addr?.split(":")[0] || "127.0.0.1";
      $("my-address").value = formatHostPort(host, info.device.listen_port);
    } catch (error) {
      console.error(error);
    }
  }

  async function loadPairedDevices() {
    const container = $("paired-devices");

    try {
      const [peers, info] = await Promise.all([invoke("get_peers"), invoke("get_info")]);
      const globalSharing = shareSettings(info.share_settings);
      if (peers.length === 0) {
        container.innerHTML = '<div class="empty-state">No trusted devices.</div>';
        return;
      }

      container.innerHTML = peers.map((peer) => renderPeerCard(peer, globalSharing)).join("");
    } catch (error) {
      console.error(error);
      container.innerHTML = '<div class="empty-state">Failed to load trusted devices.</div>';
    }
  }

  function renderPeerCard(peer, globalSharing) {
    const deviceId = String(peer.device_id ?? "");
    const mode = effectiveInputMode(globalSharing);
    return `
      <article class="device-card">
        <div class="device-row">
          <div class="device-main">
            <span class="device-icon" aria-hidden="true"></span>
            <div>
              <h3 class="device-name">${escapeHtml(peer.device_name)}</h3>
              <p class="device-meta">Port ${escapeHtml(peer.port)} - ${escapeHtml(deviceId.substring(0, 12))}</p>
            </div>
          </div>
          <div class="button-row">
            ${statusPill(globalSharing.pauseAll ? "Paused" : "Trusted", globalSharing.pauseAll ? "warn" : "good")}
            <button data-control-target="${escapeHtml(deviceId)}" class="button primary">Control</button>
            <button data-remove-peer="${escapeHtml(deviceId)}" class="button danger">Remove</button>
          </div>
        </div>
        <div class="channel-list">
          ${channelPill("Clipboard", globalSharing.shareClipboard)}
          <span class="channel ${mode === "off" ? "" : "on"}">Input ${escapeHtml(inputModeLabel(mode))}</span>
        </div>
        <p class="status-line">Sharing controls are managed from the Sharing screen.</p>
      </article>`;
  }

  async function loadDiscoveredDevices() {
    const container = $("discovered-devices");

    try {
      const devices = await invoke("get_discovered");
      if (devices.length === 0) {
        container.innerHTML = '<div class="empty-state">No nearby devices found.</div>';
        return;
      }

      container.innerHTML = devices.map((device) => {
        const address = discoveredAddress(device);
        const deviceId = String(device.device_id ?? "");
        return `
          <article class="device-card">
            <div class="device-row">
              <div class="device-main">
                <span class="device-icon" aria-hidden="true"></span>
                <div>
                  <h3 class="device-name">${escapeHtml(device.device_name)}</h3>
                  <p class="device-meta">${escapeHtml(address)}</p>
                </div>
              </div>
              <div class="button-row">
                ${statusPill("Nearby", "info")}
                <button data-pair-target="${escapeHtml(deviceId)}" class="button">Use device</button>
              </div>
            </div>
          </article>`;
      }).join("");
    } catch (error) {
      console.error(error);
      container.innerHTML = '<div class="empty-state">Discovery failed.</div>';
    }
  }

  async function removePeer(deviceId) {
    if (!confirm("Remove this trusted device?")) return;

    try {
      await invoke("remove_peer", { deviceId });
      await Promise.all([loadPairedDevices(), loadShellStatus()]);
    } catch (error) {
      alert(`Failed: ${error}`);
    }
  }

  async function setControlTarget(deviceId) {
    try {
      await invoke("set_control_target", { deviceId });
      await loadShellStatus();
    } catch (error) {
      alert(`Failed: ${error}`);
    }
  }

  async function generateCode() {
    try {
      const response = await invoke("generate_pair_code", { ttlSecs: 300 });
      $("pair-code-text").textContent = response.code;
      $("pair-code-display").classList.remove("hidden");

      if (countdownTimer) clearInterval(countdownTimer);
      countdownTimer = setInterval(() => {
        const remaining = response.expires_at_epoch_s - Math.floor(Date.now() / 1000);
        if (remaining <= 0) {
          clearInterval(countdownTimer);
          $("pair-code-expiry").textContent = "Expired";
          return;
        }
        $("pair-code-expiry").textContent = `${remaining}s`;
      }, 1000);
    } catch (error) {
      alert(`Failed: ${error}`);
    }
  }

  async function doPair() {
    const target = $("pair-target").value.trim();
    const code = $("pair-code-input").value.trim();
    const status = $("pair-status");

    if (!target || !code) {
      status.textContent = "Enter target and code.";
      return;
    }

    status.textContent = "Pairing...";
    try {
      const name = await invoke("pair_outbound", { target, code });
      status.textContent = `Paired with ${name}.`;
      await loadPairedDevices();
    } catch (error) {
      status.textContent = `Failed: ${error}`;
    }
  }

  function openPairModal() {
    $("pair-modal").classList.remove("hidden");
  }

  function closePairModal() {
    $("pair-modal").classList.add("hidden");
  }

  function setTarget(target) {
    openPairModal();
    $("pair-target").value = target;
  }

  document.addEventListener("crabpaste:open-pair-modal", openPairModal);
  document.addEventListener("click", (event) => {
    const removeButton = event.target.closest("[data-remove-peer]");
    if (removeButton) {
      removePeer(removeButton.dataset.removePeer);
      return;
    }

    const targetButton = event.target.closest("[data-pair-target]");
    if (targetButton) {
      setTarget(targetButton.dataset.pairTarget);
      return;
    }

    const controlButton = event.target.closest("[data-control-target]");
    if (controlButton) {
      setControlTarget(controlButton.dataset.controlTarget);
    }
  });

  $("open-pair").addEventListener("click", openPairModal);
  $("refresh-devices").addEventListener("click", refreshAll);
  $("generate-code").addEventListener("click", generateCode);
  $("do-pair").addEventListener("click", doPair);
  $("close-pair-modal").addEventListener("click", closePairModal);

  refreshAll();
  setInterval(refreshAll, 3000);
})();
