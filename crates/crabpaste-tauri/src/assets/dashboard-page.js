(() => {
  const {
    $,
    channelPill,
    controlLabel,
    discoveredAddress,
    effectiveInputMode,
    escapeHtml,
    formatCode,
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
    let health = null;
    try {
      health = await invoke("get_runtime_health");
      renderHealth(health);
    } catch (error) {
      console.error(error);
    }
    if (health && !health.agentOk) {
      return;
    }
    try {
      const [info, peers, discovered, debug, transfers] = await Promise.all([
        invoke("get_info"),
        invoke("get_peers"),
        invoke("get_discovered"),
        invoke("get_input_debug"),
        invoke("get_transfer_activity")
      ]);
      renderInfo(info, peers, discovered, debug);
      renderTransfers(transfers);
    } catch (error) {
      console.error(error);
      $("available-devices").innerHTML = `<div class="empty-state">${escapeHtml(t("common.failed", { error: "dashboard" }))}</div>`;
    }
  }

  function renderHealth(health) {
    const banner = $("health-banner");
    if (!banner) return;
    if (!health.agentOk) {
      banner.className = "alert danger visible";
      banner.innerHTML = `<strong>${escapeHtml(t("dashboard.healthAgentDown"))}</strong>${escapeHtml(t("dashboard.healthAgentDownHelp", { error: health.startupError ?? "" }))}`;
      return;
    }
    if (!health.discoveryActive) {
      banner.className = "alert warn visible";
      banner.innerHTML = `<strong>${escapeHtml(t("dashboard.healthDiscoveryOff"))}</strong>${escapeHtml(t("dashboard.healthDiscoveryOffHelp", { port: health.listenPort }))}`;
      return;
    }
    banner.className = "alert";
    banner.innerHTML = "";
  }

  function renderTransfers(transfers) {
    const container = $("transfer-activity");
    if (!container) return;
    if (!Array.isArray(transfers) || transfers.length === 0) {
      container.innerHTML = `<p class="status-line">${escapeHtml(t("dashboard.transfersEmpty"))}</p>`;
      return;
    }
    container.innerHTML = transfers.slice(0, 6).map((item) => {
      const direction = item.direction === "incoming" ? t("transfer.incoming") : t("transfer.outgoing");
      const tone = item.status === "completed" ? "good" : item.status === "failed" ? "danger" : "info";
      const statusLabel = t(`transfer.${item.status}`);
      const size = formatBytes(item.total_bytes);
      const detail = item.detail ? escapeHtml(item.detail) : "";
      return `
        <div class="transfer-row">
          <div class="transfer-main">
            <p class="transfer-title">${escapeHtml(direction)} · ${escapeHtml(item.peer_name)} · ${escapeHtml(t("transfer.files", { count: item.files }))} · ${escapeHtml(size)}</p>
            ${detail ? `<p class="transfer-detail" title="${detail}">${detail}</p>` : ""}
          </div>
          ${statusPill(statusLabel, tone)}
        </div>`;
    }).join("");
  }

  function formatBytes(bytes) {
    const value = Number(bytes) || 0;
    if (value < 1024) return `${value} B`;
    if (value < 1024 * 1024) return `${(value / 1024).toFixed(1)} KB`;
    if (value < 1024 * 1024 * 1024) return `${(value / (1024 * 1024)).toFixed(1)} MB`;
    return `${(value / (1024 * 1024 * 1024)).toFixed(2)} GB`;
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

    renderControlFlow(info);
    renderRecovery(debug);
    renderSharingSummary(sharing);
    renderAvailableDevices(peers, discovered, info, debug, sharing);
  }

  function renderControlFlow(info) {
    const flow = $("control-flow");
    if (!flow) return;
    const state = info.control_status?.state ?? { state: "local" };
    const isRemote = state.state === "remote";
    const meta = $("flow-local-meta");
    if (meta) meta.textContent = info.bind_addr;

    const statusEl = $("flow-status");
    const caption = $("flow-caption");
    const remoteNode = $("flow-remote-node");
    const remoteName = $("flow-remote-name");
    const remoteMeta = $("flow-remote-meta");

    if (isRemote) {
      flow.classList.add("remote");
      remoteNode?.classList.add("active");
      remoteName.textContent = info.control_status?.active_client_name || t("control.remote");
      remoteMeta.textContent = t("flow.controllingMeta");
      caption.textContent = t("flow.captionRemote");
      statusEl.textContent = t("control.remote");
      statusEl.className = "pill warn";
    } else {
      flow.classList.remove("remote");
      remoteNode?.classList.remove("active");
      remoteName.textContent = t("flow.noTarget");
      remoteMeta.textContent = t("flow.noTargetMeta");
      caption.textContent = t("flow.captionLocal");
      statusEl.textContent = t("common.local");
      statusEl.className = "pill info";
    }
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
