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
    statusPill,
    t
  } = window.CrabpasteUI;

  let countdownTimer = null;
  let latestAddress = "";

  initShell({ activePage: "dashboard" });

  async function refreshDashboard() {
    try {
      const [info, peers, discovered, debug] = await Promise.all([
        invoke("get_info"),
        invoke("get_peers"),
        invoke("get_discovered"),
        invoke("get_input_debug")
      ]);
      renderInfo(info, peers, discovered, debug);
    } catch (error) {
      console.error(error);
      $("available-devices").innerHTML = `<div class="empty-state">${escapeHtml(t("common.failed", { error: "dashboard" }))}</div>`;
    }
  }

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

  function renderInfo(info, peers, discovered, debug) {
    const sharing = shareSettings(info.share_settings);
    const mode = effectiveInputMode(sharing);
    const enabledCount = [sharing.shareClipboard, mode !== "off"].filter(Boolean).length;
    const control = controlLabel(info.control_status);
    latestAddress = info.bind_addr;

    $("dashboard-device").textContent = t("dashboard.deviceMeta", { name: info.device.device_name, address: info.bind_addr });
    $("dashboard-address").textContent = info.bind_addr;
    $("tile-control").textContent = control === t("common.local") ? t("common.local") : t("control.remote");
    $("tile-control-note").textContent = control === t("common.local") ? t("dashboard.controlLocalNote") : control;
    $("tile-paired").textContent = peers.length;
    $("tile-paired-note").textContent = peers.length === 1 ? t("dashboard.pairedNoteOne") : t("dashboard.pairedNote");
    $("tile-nearby").textContent = discovered.length;
    $("tile-sharing").textContent = sharing.pauseAll ? t("common.paused") : `${enabledCount}/2`;
    $("tile-sharing-note").textContent = sharing.pauseAll ? t("dashboard.tilePausedNote") : inputModeLabel(mode);
    $("recovery-status").textContent = control === t("common.local")
      ? t("dashboard.recoveryLocal")
      : t("dashboard.recoveryRemote");

    renderRecovery(debug);
    renderSharingSummary(sharing);
    renderAvailableDevices(peers, discovered, info, debug, sharing);
  }

  function renderRecovery(debug) {
    const platform = debug?.platform ?? {};
    const items = [
      statusPill(platform.input_desktop_is_default ? t("dashboard.desktopReady") : t("common.secureDesktop"), platform.input_desktop_is_default ? "good" : "warn"),
      statusPill(platform.capture_thread_running ? t("dashboard.captureLive") : t("dashboard.captureStopped"), platform.capture_thread_running ? "good" : "danger")
    ];
    if (debug?.input_recovery_active) items.push(statusPill(t("dashboard.recovery"), "warn"));
    if (platform.block_mouse || platform.block_keyboard) items.push(statusPill(t("dashboard.inputBlocked"), "warn"));
    $("dashboard-recovery").innerHTML = items.join("");
    if (debug?.input_recovery_active) {
      $("recovery-status").textContent = t("dashboard.recovering");
    }
  }

  function renderSharingSummary(sharing) {
    const mode = effectiveInputMode(sharing);
    $("sharing-summary").innerHTML = [
      channelPill(t("common.clipboard"), sharing.shareClipboard),
      `<span class="channel ${mode === "off" ? "" : "on"}">${escapeHtml(t("common.input"))} ${escapeHtml(inputModeLabel(mode))}</span>`,
      channelPill(t("common.paused"), sharing.pauseAll)
    ].join("");
  }

  function renderAvailableDevices(peers, discovered, info, debug, globalSharing) {
    const container = $("available-devices");
    const trustedById = new Map(peers.map((peer) => [String(peer.device_id ?? ""), peer]));
    const activeIds = new Set(debug?.active_connection_ids ?? []);
    if (discovered.length === 0) {
      container.innerHTML = `<div class="empty-state">${escapeHtml(t("dashboard.noAvailable"))}</div>`;
      return;
    }

    const layouts = info.screen_layouts ?? [];
    container.innerHTML = discovered.map((device) => {
      const deviceId = String(device.device_id ?? "");
      const peer = trustedById.get(deviceId);
      const layout = layouts.find((item) => item.device_id === deviceId);
      const connected = activeIds.has(deviceId);
      const trusted = Boolean(peer);
      const paused = globalSharing.pauseAll;
      const mode = effectiveInputMode(globalSharing);
      const disabled = !connected || paused || mode === "off";
      const status = connected
        ? { label: paused ? t("common.paused") : t("common.connected"), tone: paused ? "warn" : "good" }
        : trusted
          ? { label: t("common.available"), tone: "info" }
          : { label: t("common.new"), tone: "info" };
      const address = discoveredAddress(device);
      return `
        <article class="device-card">
          <div class="device-row">
            <div class="device-main">
              <span class="device-icon" aria-hidden="true"></span>
              <div>
                <h3 class="device-name">${escapeHtml(device.device_name)}</h3>
                <p class="device-meta">${escapeHtml(layout?.position ?? address)}</p>
              </div>
            </div>
            <div class="button-row">
              ${statusPill(status.label, status.tone)}
              ${trusted
                ? `<button data-control-target="${escapeHtml(deviceId)}" class="button primary" ${disabled ? "disabled" : ""}>${escapeHtml(t("common.control"))}</button>`
                : `<button data-pair-address="${escapeHtml(address)}" class="button primary">${escapeHtml(t("common.pair"))}</button>`}
            </div>
          </div>
          <div class="channel-list">
            ${channelPill(t("common.clipboard"), globalSharing.shareClipboard)}
            <span class="channel ${mode === "off" ? "" : "on"}">${escapeHtml(t("common.input"))} ${escapeHtml(inputModeLabel(mode))}</span>
          </div>
        </article>`;
    }).join("");
  }

  async function returnLocal() {
    try {
      await invoke("return_control_to_local");
      await Promise.all([refreshDashboard(), loadShellStatus()]);
    } catch (error) {
      alert(t("common.failed", { error }));
    }
  }

  async function generateCode() {
    try {
      const response = await invoke("generate_pair_code", { ttlSecs: 300 });
      $("pair-code-text").textContent = formatCode(response.code);
      updateCodeCountdown(response.expires_at_epoch_s);
      if (countdownTimer) clearInterval(countdownTimer);
      countdownTimer = setInterval(() => updateCodeCountdown(response.expires_at_epoch_s), 1000);
    } catch (error) {
      $("pair-code-expiry").textContent = t("common.failed", { error });
    }
  }

  function formatCode(code) {
    return String(code ?? "").replace(/(\d{3})(\d{3})/, "$1 $2");
  }

  function updateCodeCountdown(expiresAt) {
    const remaining = expiresAt - Math.floor(Date.now() / 1000);
    if (remaining <= 0) {
      $("pair-code-expiry").textContent = t("pairing.expired");
      if (countdownTimer) clearInterval(countdownTimer);
      return;
    }
    const minutes = String(Math.floor(remaining / 60)).padStart(2, "0");
    const seconds = String(remaining % 60).padStart(2, "0");
    $("pair-code-expiry").textContent = `${minutes}:${seconds}`;
  }

  async function copyAddress() {
    try {
      if (!navigator.clipboard) throw new Error("clipboard unavailable");
      await navigator.clipboard.writeText(latestAddress);
      $("copy-address").textContent = t("common.copied");
      setTimeout(() => {
        $("copy-address").textContent = t("common.copy");
      }, 1200);
    } catch {
      $("copy-address").textContent = t("common.copyFailed");
    }
  }

  async function setControlTarget(deviceId) {
    try {
      await invoke("set_control_target", { deviceId });
      await Promise.all([refreshDashboard(), loadShellStatus()]);
    } catch (error) {
      alert(t("common.failed", { error }));
    }
  }

  document.addEventListener("click", async (event) => {
    const target = event.target.closest("[data-control-target]");
    if (target) {
      setControlTarget(target.dataset.controlTarget);
      return;
    }

    const pairAddress = event.target.closest("[data-pair-address]");
    if (pairAddress) {
      window.location.href = `crabpaste_ui_pairing.html?target=${encodeURIComponent(pairAddress.dataset.pairAddress)}`;
    }
  });

  $("return-local").addEventListener("click", returnLocal);
  $("generate-code").addEventListener("click", generateCode);
  $("copy-address").addEventListener("click", copyAddress);
  refreshDashboard();
  setInterval(refreshDashboard, 3000);
})();
