import {
  channelPill,
  copyAddressToClipboard,
  emptyState,
  generatePairCode,
  inputChannelChip,
  renderDeviceCard,
  returnControlToLocal,
  statusPill,
  syncPairingCodeDisplay
} from "../components/ui.js";
import { t } from "../i18n.js";
import {
  $,
  controlLabel,
  discoveredAddress,
  effectiveInputMode,
  escapeHtml,
  formatBytes,
  inputModeLabel,
  isRemoteControl,
  localShareAddress,
  shareSettings
} from "../utils.js";

let latestAddress = "";

export function mount(container) {
  container.innerHTML = `
    <div class="page-header">
      <div>
        <h1 class="page-title" data-i18n="nav.dashboard">Dashboard</h1>
        <p class="page-meta" id="dashboard-device">${t("common.loading")}</p>
      </div>
      <div class="button-row">
        <button id="return-local" class="button" data-i18n="common.returnLocal">Return local</button>
        <a class="button" href="#pairing" data-i18n="nav.pairing">Pairing</a>
      </div>
    </div>

    <section class="hero-grid">
      <article id="control-flow" class="control-flow">
        <div class="flow-node active">
          <span class="flow-node-role" data-i18n="flow.thisPc">This PC</span>
          <p class="flow-node-name truncate" id="flow-local-name">-</p>
          <span class="flow-node-meta truncate" id="flow-local-meta">-</span>
        </div>
        <div class="flow-connector">
          <span class="flow-caption" id="flow-caption" data-i18n="flow.captionLocal">Input stays local</span>
          <span class="flow-arrow" aria-hidden="true"></span>
          <span id="flow-status" class="pill info" data-i18n="common.local">Local</span>
        </div>
        <div class="flow-node" id="flow-remote-node">
          <span class="flow-node-role" data-i18n="flow.target">Control target</span>
          <p class="flow-node-name truncate" id="flow-remote-name" data-i18n="flow.noTarget">No active target</p>
          <span class="flow-node-meta truncate" id="flow-remote-meta" data-i18n="flow.noTargetMeta">Cross a screen edge to take control</span>
        </div>
      </article>

      <article class="pair-card">
        <p class="eyebrow" data-i18n="dashboard.pairCode">Pairing code</p>
        <p id="pair-code-text" class="pair-code">------</p>
        <p id="pair-code-expiry" class="status-line" data-i18n="dashboard.pairingHint">Generate a code when pairing another PC.</p>
        <div class="button-row" style="margin-top: 12px;">
          <button id="generate-code" class="button primary" data-i18n="dashboard.generateCode">Generate code</button>
          <a class="button ghost" href="#pairing" data-i18n="dashboard.openPairing">Open pairing</a>
        </div>
      </article>
    </section>

    <div class="grid four">
      <article class="status-tile">
        <p class="tile-label" data-i18n="common.control">Control</p>
        <p class="tile-value" id="tile-control">-</p>
        <p class="tile-note truncate" id="tile-control-note">-</p>
      </article>
      <article class="status-tile">
        <p class="tile-label" data-i18n="dashboard.pairedLabel">Paired</p>
        <p class="tile-value" id="tile-paired">0</p>
        <p class="tile-note truncate" id="tile-paired-note">${t("dashboard.pairedNote")}</p>
      </article>
      <article class="status-tile">
        <p class="tile-label" data-i18n="common.nearby">Nearby</p>
        <p class="tile-value" id="tile-nearby">0</p>
        <p class="tile-note truncate" data-i18n="dashboard.tileNearbyNote">mDNS discovery</p>
      </article>
      <article class="status-tile">
        <p class="tile-label" data-i18n="nav.sharing">Sharing</p>
        <p class="tile-value" id="tile-sharing">-</p>
        <p class="tile-note truncate" id="tile-sharing-note">-</p>
      </article>
    </div>

    <section class="section split">
      <div>
        <h2 class="section-heading" data-i18n="dashboard.connectionMap">Device connections</h2>
        <div id="available-devices" class="grid"></div>
      </div>
      <aside>
        <h2 class="section-heading" data-i18n="dashboard.sharingStatus">Sharing status</h2>
        <div class="tool-panel panel-padded">
          <div class="device-row">
            <p class="toggle-title" data-i18n="dashboard.sharingTitle">Global sharing settings</p>
            <a class="button" href="#settings" data-i18n="dashboard.sharingManage">Manage sharing</a>
          </div>
          <div id="sharing-summary" class="channel-list"></div>
        </div>

        <h2 class="section-heading" style="margin-top: 20px;" data-i18n="dashboard.transfers">File transfers</h2>
        <div class="tool-panel panel-padded">
          <div id="transfer-activity" class="transfer-list"></div>
        </div>
      </aside>
    </section>

    <details class="diagnostics">
      <summary data-i18n="dashboard.diagnostics">Diagnostics</summary>
      <div class="diagnostics-body">
        <div class="diagnostics-block">
          <p class="eyebrow" data-i18n="flow.thisPc">This PC</p>
          <div class="copy-line">
            <span id="dashboard-address" class="mono truncate">-</span>
            <button id="copy-address" class="button ghost" data-i18n="common.copy">Copy</button>
          </div>
        </div>
        <div class="diagnostics-block">
          <p class="eyebrow" data-i18n="dashboard.recoveryEyebrow">Input recovery</p>
          <div id="dashboard-recovery" class="channel-list"></div>
          <div class="button-row" style="margin-top: 10px;">
            <span class="kbd">Ctrl</span>
            <span class="kbd">Alt</span>
            <span class="kbd">L</span>
          </div>
          <p class="status-line" id="recovery-status" data-i18n="dashboard.recoveryLocal">Local control is available from this device.</p>
        </div>
      </div>
    </details>`;

  syncPairingCodeDisplay();
  $("return-local")?.addEventListener("click", returnControlToLocal);
  $("generate-code")?.addEventListener("click", () => generatePairCode($("generate-code")));
  $("copy-address")?.addEventListener("click", () => copyAddressToClipboard(latestAddress, $("copy-address")));
}

export function render(snapshot) {
  if (snapshot.health && !snapshot.health.agentOk) return;
  if (snapshot.error || !snapshot.info) {
    if (snapshot.error && $("available-devices")) {
      $("available-devices").innerHTML = emptyState(t("common.failed", { error: snapshot.error }));
    }
    return;
  }

  const { info, peers, discovered, debug, transfers } = snapshot;
  const sharing = shareSettings(info.share_settings);
  const mode = effectiveInputMode(sharing);
  const enabledCount = [sharing.shareClipboard, mode !== "off"].filter(Boolean).length;
  const remote = isRemoteControl(info.control_status);
  const control = controlLabel(info.control_status);
  latestAddress = localShareAddress(info);

  $("dashboard-device").textContent = t("dashboard.deviceMeta", {
    name: info.device.device_name,
    address: info.bind_addr
  });
  $("dashboard-address").textContent = latestAddress;
  $("tile-control").textContent = remote ? t("control.remote") : t("common.local");
  $("tile-control-note").textContent = remote ? control : t("dashboard.controlLocalNote");
  $("tile-paired").textContent = peers.length;
  $("tile-paired-note").textContent = peers.length === 1 ? t("dashboard.pairedNoteOne") : t("dashboard.pairedNote");
  $("tile-nearby").textContent = discovered.length;
  $("tile-sharing").textContent = sharing.pauseAll ? t("common.paused") : `${enabledCount}/2`;
  $("tile-sharing-note").textContent = sharing.pauseAll ? t("dashboard.tilePausedNote") : inputModeLabel(mode);
  $("recovery-status").textContent = remote ? t("dashboard.recoveryRemote") : t("dashboard.recoveryLocal");

  renderControlFlow(info, remote);
  renderRecovery(debug);
  renderSharingSummary(sharing, mode);
  renderAvailableDevices(peers, discovered, info, debug, sharing, mode);
  renderTransfers(transfers);
}

function renderControlFlow(info, remote) {
  const flow = $("control-flow");
  if (!flow) return;
  const localName = $("flow-local-name");
  if (localName) localName.textContent = info.device.device_name;
  const meta = $("flow-local-meta");
  if (meta) meta.textContent = info.bind_addr;

  const statusEl = $("flow-status");
  const caption = $("flow-caption");
  const remoteNode = $("flow-remote-node");
  const remoteName = $("flow-remote-name");
  const remoteMeta = $("flow-remote-meta");

  flow.classList.toggle("remote", remote);
  remoteNode?.classList.toggle("active", remote);
  if (remote) {
    remoteName.textContent = info.control_status?.active_client_name || t("control.remote");
    remoteMeta.textContent = t("flow.controllingMeta");
    caption.textContent = t("flow.captionRemote");
    statusEl.textContent = t("control.remote");
    statusEl.className = "pill warn";
  } else {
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
    statusPill(
      platform.input_desktop_is_default ? t("dashboard.desktopReady") : t("common.secureDesktop"),
      platform.input_desktop_is_default ? "good" : "warn"
    ),
    statusPill(
      platform.capture_thread_running ? t("dashboard.captureLive") : t("dashboard.captureStopped"),
      platform.capture_thread_running ? "good" : "danger"
    )
  ];
  if (debug?.input_recovery_active) items.push(statusPill(t("dashboard.recovery"), "warn"));
  if (platform.block_mouse || platform.block_keyboard) items.push(statusPill(t("dashboard.inputBlocked"), "warn"));
  $("dashboard-recovery").innerHTML = items.join("");
  if (debug?.input_recovery_active) {
    $("recovery-status").textContent = t("dashboard.recovering");
  }
}

function renderSharingSummary(sharing, mode) {
  $("sharing-summary").innerHTML = [
    channelPill(t("common.clipboard"), sharing.shareClipboard),
    inputChannelChip(mode),
    channelPill(t("common.paused"), sharing.pauseAll)
  ].join("");
}

function renderAvailableDevices(peers, discovered, info, debug, globalSharing, mode) {
  const container = $("available-devices");
  if (!container) return;
  if (discovered.length === 0) {
    container.innerHTML = emptyState(t("dashboard.noAvailable"));
    return;
  }

  const trustedById = new Map(peers.map((peer) => [String(peer.device_id ?? ""), peer]));
  const activeIds = new Set(debug?.active_connection_ids ?? []);
  const layouts = info.screen_layouts ?? [];

  container.innerHTML = discovered.map((device) => {
    const deviceId = String(device.device_id ?? "");
    const trusted = trustedById.has(deviceId);
    const connected = activeIds.has(deviceId);
    const paused = globalSharing.pauseAll;
    const disabled = !connected || paused || mode === "off";
    const status = connected
      ? { label: paused ? t("common.paused") : t("common.connected"), tone: paused ? "warn" : "good" }
      : { label: trusted ? t("common.available") : t("common.new"), tone: "info" };
    const address = discoveredAddress(device);
    const layout = layouts.find((item) => item.device_id === deviceId);
    const positionMeta =
      layout?.position && layout.position !== "center"
        ? t(`layout.position.${layout.position}`)
        : address;
    const actionsHtml = `
      ${statusPill(status.label, status.tone)}
      ${trusted
        ? `<button data-control-target="${escapeHtml(deviceId)}" class="button primary" ${disabled ? "disabled" : ""}>${escapeHtml(t("common.control"))}</button>`
        : `<button data-pair-address="${escapeHtml(address)}" class="button primary">${escapeHtml(t("common.pair"))}</button>`}`;
    const footerHtml = `<div class="channel-list">${channelPill(t("common.clipboard"), globalSharing.shareClipboard)}${inputChannelChip(mode)}</div>`;
    return renderDeviceCard({
      name: device.device_name,
      meta: positionMeta,
      actionsHtml,
      footerHtml
    });
  }).join("");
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
          <p class="transfer-title truncate">${escapeHtml(direction)} · ${escapeHtml(item.peer_name)} · ${escapeHtml(t("transfer.files", { count: item.files }))} · ${escapeHtml(size)}</p>
          ${detail ? `<p class="transfer-detail truncate" title="${detail}">${detail}</p>` : ""}
        </div>
        ${statusPill(statusLabel, tone)}
      </div>`;
  }).join("");
}
