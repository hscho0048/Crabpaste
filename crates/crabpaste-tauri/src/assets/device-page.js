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
    statusPill,
    t
  } = window.CrabpasteUI;

  initShell({ activePage: "devices" });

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
    const container = $("paired-devices");
    const nearbyContainer = $("discovered-devices");
    try {
      const [peers, discovered, info, debug] = await Promise.all([
        invoke("get_peers"),
        invoke("get_discovered"),
        invoke("get_info"),
        invoke("get_input_debug")
      ]);
      const globalSharing = shareSettings(info.share_settings);
      const trustedIds = new Set(peers.map((peer) => String(peer.device_id ?? "")));
      const activeIds = new Set(debug?.active_connection_ids ?? []);
      renderDiscoveredDevices(discovered, trustedIds);
      renderPairedDevices(peers, discovered, activeIds, globalSharing);
    } catch (error) {
      console.error(error);
      nearbyContainer.innerHTML = `<div class="empty-state">${escapeHtml(t("devices.failedAvailable"))}</div>`;
      container.innerHTML = `<div class="empty-state">${escapeHtml(t("devices.failedSaved"))}</div>`;
    }
  }

  function renderPairedDevices(peers, discovered, activeIds, globalSharing) {
    const container = $("paired-devices");
    if (peers.length === 0) {
      container.innerHTML = `<div class="empty-state">${escapeHtml(t("devices.noSaved"))}</div>`;
      return;
    }

    const discoveredById = new Map(discovered.map((device) => [String(device.device_id ?? ""), device]));
    container.innerHTML = peers.map((peer) => (
      renderPeerCard(peer, discoveredById.get(String(peer.device_id ?? "")), activeIds, globalSharing)
    )).join("");
  }

  function renderPeerCard(peer, discoveredPeer, activeIds, globalSharing) {
    const deviceId = String(peer.device_id ?? "");
    const mode = effectiveInputMode(globalSharing);
    const connected = activeIds.has(deviceId);
    const available = Boolean(discoveredPeer);
    const disabled = !connected || globalSharing.pauseAll || mode === "off";
    const status = connected
      ? { label: globalSharing.pauseAll ? t("common.paused") : t("common.connected"), tone: globalSharing.pauseAll ? "warn" : "good" }
      : available
        ? { label: t("common.available"), tone: "info" }
        : { label: t("common.offline"), tone: "danger" };
    const meta = available
      ? `${discoveredAddress(discoveredPeer)} - ${deviceId.substring(0, 12)}`
      : t("devices.savedPairingMeta", { port: peer.port, id: deviceId.substring(0, 12) });
    return `
      <article class="device-card${connected || available ? "" : " offline"}">
        <div class="device-row">
          <div class="device-main">
            <span class="device-icon" aria-hidden="true"></span>
            <div>
              <h3 class="device-name">${escapeHtml(peer.device_name)}</h3>
              <p class="device-meta">${escapeHtml(meta)}</p>
            </div>
          </div>
          <div class="button-row">
            ${statusPill(status.label, status.tone)}
            <button data-control-target="${escapeHtml(deviceId)}" class="button primary" ${disabled ? "disabled" : ""}>${escapeHtml(t("common.control"))}</button>
            <button data-remove-peer="${escapeHtml(deviceId)}" class="button danger">${escapeHtml(t("common.remove"))}</button>
          </div>
        </div>
        <div class="channel-list">
          ${channelPill(t("common.clipboard"), globalSharing.shareClipboard)}
          <span class="channel ${mode === "off" ? "" : "on"}">${escapeHtml(t("common.input"))} ${escapeHtml(inputModeLabel(mode))}</span>
        </div>
        <p class="status-line">${escapeHtml(t("devices.sharingManaged"))}</p>
      </article>`;
  }

  function renderDiscoveredDevices(devices, trustedIds) {
    const container = $("discovered-devices");
    if (devices.length === 0) {
      container.innerHTML = `<div class="empty-state">${escapeHtml(t("devices.noAvailable"))}</div>`;
      return;
    }

    container.innerHTML = devices.map((device) => {
      const address = discoveredAddress(device);
      const deviceId = String(device.device_id ?? "");
      const trusted = trustedIds.has(deviceId);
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
              ${statusPill(trusted ? t("common.saved") : t("common.available"), trusted ? "good" : "info")}
              ${trusted
                ? `<button class="button" disabled>${escapeHtml(t("common.saved"))}</button>`
                : `<button data-pair-address="${escapeHtml(address)}" class="button primary">${escapeHtml(t("common.pair"))}</button>`}
            </div>
          </div>
        </article>`;
    }).join("");
  }

  async function removePeer(deviceId) {
    if (!confirm(t("devices.removeConfirm"))) return;

    try {
      await invoke("remove_peer", { deviceId });
      await Promise.all([refreshAll(), loadShellStatus()]);
    } catch (error) {
      alert(t("common.failed", { error }));
    }
  }

  async function setControlTarget(deviceId) {
    try {
      await invoke("set_control_target", { deviceId });
      await loadShellStatus();
    } catch (error) {
      alert(t("common.failed", { error }));
    }
  }

  document.addEventListener("click", (event) => {
    const removeButton = event.target.closest("[data-remove-peer]");
    if (removeButton) {
      removePeer(removeButton.dataset.removePeer);
      return;
    }

    const pairAddress = event.target.closest("[data-pair-address]");
    if (pairAddress) {
      window.location.href = `crabpaste_ui_pairing.html?target=${encodeURIComponent(pairAddress.dataset.pairAddress)}`;
      return;
    }

    const controlButton = event.target.closest("[data-control-target]");
    if (controlButton) {
      setControlTarget(controlButton.dataset.controlTarget);
    }
  });

  $("refresh-devices").addEventListener("click", refreshAll);

  refreshAll();
  setInterval(refreshAll, 3000);
})();
