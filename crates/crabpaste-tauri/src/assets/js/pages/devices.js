import { invoke, showToast } from "../api.js";
import {
  channelPill,
  emptyState,
  inputChannelChip,
  renderDeviceCard,
  statusPill
} from "../components/ui.js";
import { t } from "../i18n.js";
import { refreshNow } from "../store.js";
import { $, discoveredAddress, effectiveInputMode, escapeHtml, shareSettings } from "../utils.js";

let clickHandler = null;

export function mount(container) {
  container.innerHTML = `
    <div class="page-header">
      <div>
        <h1 class="page-title" data-i18n="nav.devices">Devices</h1>
        <p class="page-meta" data-i18n="devices.pageMeta">Available devices first, saved pairings below.</p>
      </div>
      <div class="button-row">
        <button id="refresh-devices" class="button" data-i18n="common.refresh">Refresh</button>
        <a href="#pairing" class="button primary" data-i18n="devices.pairManually">Pair manually</a>
      </div>
    </div>

    <section>
      <h2 class="section-heading" data-i18n="devices.availableDevices">Available devices</h2>
      <div id="discovered-devices" class="grid"></div>
    </section>

    <section class="section">
      <h2 class="section-heading" data-i18n="devices.savedDevices">Saved devices</h2>
      <div id="paired-devices" class="grid"></div>
    </section>`;

  $("refresh-devices")?.addEventListener("click", () => refreshNow({ forceNotify: true }));
  clickHandler = (event) => {
    const removeButton = event.target.closest("[data-remove-peer]");
    if (removeButton) removePeer(removeButton.dataset.removePeer, removeButton);
  };
  container.addEventListener("click", clickHandler);
}

export function unmount(container) {
  if (clickHandler) {
    container.removeEventListener("click", clickHandler);
    clickHandler = null;
  }
}

export function render(snapshot) {
  const nearbyContainer = $("discovered-devices");
  const pairedContainer = $("paired-devices");
  if (!nearbyContainer || !pairedContainer) return;

  if (snapshot.error || !snapshot.info) {
    if (snapshot.error) {
      nearbyContainer.innerHTML = emptyState(t("devices.failedAvailable"));
      pairedContainer.innerHTML = emptyState(t("devices.failedSaved"));
    }
    return;
  }

  const { peers, discovered, info, debug } = snapshot;
  const globalSharing = shareSettings(info.share_settings);
  const trustedIds = new Set(peers.map((peer) => String(peer.device_id ?? "")));
  const activeIds = new Set(debug?.active_connection_ids ?? []);

  renderDiscoveredDevices(nearbyContainer, discovered, trustedIds);
  renderPairedDevices(pairedContainer, peers, discovered, activeIds, globalSharing);
}

function renderDiscoveredDevices(container, devices, trustedIds) {
  if (devices.length === 0) {
    container.innerHTML = emptyState(t("dashboard.noAvailable"));
    return;
  }

  container.innerHTML = devices.map((device) => {
    const address = discoveredAddress(device);
    const deviceId = String(device.device_id ?? "");
    const trusted = trustedIds.has(deviceId);
    const actionsHtml = `
      ${statusPill(trusted ? t("common.saved") : t("common.available"), trusted ? "good" : "info")}
      ${trusted
        ? `<button class="button" disabled>${escapeHtml(t("common.saved"))}</button>`
        : `<button data-pair-address="${escapeHtml(address)}" class="button primary">${escapeHtml(t("common.pair"))}</button>`}`;
    return renderDeviceCard({ name: device.device_name, meta: address, actionsHtml });
  }).join("");
}

function renderPairedDevices(container, peers, discovered, activeIds, globalSharing) {
  if (peers.length === 0) {
    container.innerHTML = emptyState(t("devices.noSaved"));
    return;
  }

  const discoveredById = new Map(discovered.map((device) => [String(device.device_id ?? ""), device]));
  const mode = effectiveInputMode(globalSharing);

  container.innerHTML = peers.map((peer) => {
    const deviceId = String(peer.device_id ?? "");
    const discoveredPeer = discoveredById.get(deviceId);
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
    const actionsHtml = `
      ${statusPill(status.label, status.tone)}
      <button data-control-target="${escapeHtml(deviceId)}" class="button primary" ${disabled ? "disabled" : ""}>${escapeHtml(t("common.control"))}</button>
      <button data-remove-peer="${escapeHtml(deviceId)}" class="button danger">${escapeHtml(t("common.remove"))}</button>`;
    const footerHtml = `
      <div class="channel-list">${channelPill(t("common.clipboard"), globalSharing.shareClipboard)}${inputChannelChip(mode)}</div>
      <p class="status-line">${escapeHtml(t("devices.sharingManaged"))}</p>`;

    return renderDeviceCard({
      name: peer.device_name,
      meta,
      offline: !connected && !available,
      actionsHtml,
      footerHtml
    });
  }).join("");
}

async function removePeer(deviceId, buttonEl = null) {
  if (!confirm(t("devices.removeConfirm"))) return;
  if (buttonEl) buttonEl.disabled = true;
  try {
    await invoke("remove_peer", { deviceId });
    await refreshNow({ forceNotify: true });
  } catch (error) {
    showToast(t("common.failed", { error }), "danger");
  } finally {
    if (buttonEl && buttonEl.isConnected) buttonEl.disabled = false;
  }
}
