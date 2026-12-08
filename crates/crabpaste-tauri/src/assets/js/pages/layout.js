import { invoke, showToast } from "../api.js";
import { emptyState, inputChannelChip, renderDeviceCard, statusPill } from "../components/ui.js";
import { t } from "../i18n.js";
import { refreshNow } from "../store.js";
import { $, effectiveInputMode, escapeHtml, shareSettings } from "../utils.js";

const positions = ["top", "left", "right", "bottom"];
let localInfo = null;
let peers = [];
let activeDeviceIds = new Set();
let assignments = {};
let selectedDeviceId = null;
let dirty = false;
let isDragging = false;
let handlers = [];

export function mount(container) {
  dirty = false;
  isDragging = false;
  container.innerHTML = `
    <div class="page-header">
      <div>
        <h1 class="page-title" data-i18n="layout.pageTitle">Screen layout</h1>
        <p class="page-meta" id="layout-summary">${t("common.loading")}</p>
      </div>
      <div class="button-row">
        <button id="auto-layout" class="button" data-i18n="layout.autoPlace">Auto place</button>
        <button id="save-layout" class="button primary" data-i18n="layout.saveLayout">Save layout</button>
      </div>
    </div>

    <div class="split">
      <section>
        <h2 class="section-heading" data-i18n="layout.canvas">Canvas</h2>
        <div class="layout-canvas" id="layout-canvas">
          <div class="drop-zone empty" data-position="top" data-i18n="layout.position.top" style="grid-column: 2; grid-row: 1;">${t("layout.position.top")}</div>
          <div class="drop-zone empty" data-position="left" data-i18n="layout.position.left" style="grid-column: 1; grid-row: 2;">${t("layout.position.left")}</div>
          <div class="host-zone" id="host-zone" style="grid-column: 2; grid-row: 2;"></div>
          <div class="drop-zone empty" data-position="right" data-i18n="layout.position.right" style="grid-column: 3; grid-row: 2;">${t("layout.position.right")}</div>
          <div class="drop-zone empty" data-position="bottom" data-i18n="layout.position.bottom" style="grid-column: 2; grid-row: 3;">${t("layout.position.bottom")}</div>
        </div>
      </section>
      <aside>
        <h2 class="section-heading" data-i18n="nav.devices">Devices</h2>
        <div id="layout-devices" class="grid"></div>
        <section class="section">
          <h2 class="section-heading" data-i18n="layout.selected">Selected</h2>
          <div id="layout-inspector" class="tool-panel panel-padded"></div>
        </section>
      </aside>
    </div>`;

  const onDragStart = (event) => {
    const card = event.target.closest("[data-layout-device]");
    if (!card) return;
    isDragging = true;
    event.dataTransfer.setData("text/plain", card.dataset.layoutDevice);
    selectedDeviceId = card.dataset.layoutDevice;
  };
  const onDragEnd = () => {
    isDragging = false;
    // A drop outside any zone never fires dragleave on the last one.
    container.querySelectorAll(".drag-over").forEach((zone) => zone.classList.remove("drag-over"));
  };
  const onDragOver = (event) => {
    const zone = event.target.closest("[data-position]");
    if (!zone) return;
    event.preventDefault();
    zone.classList.add("drag-over");
  };
  const onDragLeave = (event) => {
    const zone = event.target.closest("[data-position]");
    if (!zone || zone.contains(event.relatedTarget)) return;
    zone.classList.remove("drag-over");
  };
  const onDrop = (event) => {
    isDragging = false;
    const zone = event.target.closest("[data-position]");
    if (!zone) return;
    event.preventDefault();
    zone.classList.remove("drag-over");
    const deviceId = event.dataTransfer.getData("text/plain");
    if (deviceId) assignDevice(deviceId, zone.dataset.position);
  };
  const onClick = (event) => {
    const card = event.target.closest("[data-layout-device]");
    if (card) {
      selectedDeviceId = card.dataset.layoutDevice;
      renderInspector();
    }
    const place = event.target.closest("[data-place]");
    if (place) {
      assignDevice(place.dataset.device, place.dataset.place);
      return;
    }
    const clear = event.target.closest("[data-clear-device]");
    if (clear) {
      clearDevice(clear.dataset.clearDevice);
    }
  };

  handlers = [
    ["dragstart", onDragStart],
    ["dragend", onDragEnd],
    ["dragover", onDragOver],
    ["dragleave", onDragLeave],
    ["drop", onDrop],
    ["click", onClick]
  ];
  for (const [type, fn] of handlers) {
    container.addEventListener(type, fn);
  }

  $("auto-layout")?.addEventListener("click", autoLayout);
  $("save-layout")?.addEventListener("click", saveLayout);
}

export function unmount(container) {
  for (const [type, fn] of handlers) {
    container.removeEventListener(type, fn);
  }
  handlers = [];
}

export function render(snapshot) {
  if (!$("layout-canvas") || isDragging) return;
  if (snapshot.error) {
    $("layout-summary").textContent = t("layout.failed");
    return;
  }
  if (!snapshot.info) return;

  localInfo = snapshot.info;
  activeDeviceIds = new Set(snapshot.debug?.active_connection_ids ?? []);
  const discoveredIds = new Set((snapshot.discovered ?? []).map((device) => String(device.device_id ?? "")));
  peers = (snapshot.peers ?? []).filter((peer) => {
    const deviceId = String(peer.device_id ?? "");
    return activeDeviceIds.has(deviceId) || discoveredIds.has(deviceId);
  });

  const availableIds = new Set(peers.map((peer) => String(peer.device_id ?? "")));
  if (!dirty) {
    assignments = {};
    for (const layout of localInfo.screen_layouts ?? []) {
      if (
        layout.device_id !== localInfo.device.device_id &&
        layout.position !== "center" &&
        availableIds.has(layout.device_id)
      ) {
        assignments[layout.position] = layout.device_id;
      }
    }
  }
  if (selectedDeviceId && !availableIds.has(selectedDeviceId)) selectedDeviceId = null;
  if (!selectedDeviceId && peers[0]) selectedDeviceId = peers[0].device_id;
  renderLayout();
}

function positionLabel(position) {
  return t(`layout.position.${position}`);
}

function renderLayout() {
  if (!localInfo) return;
  // Unsaved edits can still name a peer that went offline; don't count it.
  const count = Object.values(assignments).filter((id) => peers.some((peer) => peer.device_id === id)).length;
  $("layout-summary").textContent = t("layout.assignedSummary", {
    name: localInfo.device.device_name,
    count,
    plural: count === 1 ? "" : "s"
  });
  renderHost();
  renderDropZones();
  renderDevices();
  renderInspector();
}

function renderHost() {
  $("host-zone").innerHTML = `
    <div class="layout-card host">
      <p class="layout-card-title">${escapeHtml(localInfo.device.device_name)}</p>
      <p class="layout-card-meta">${escapeHtml(t("layout.hostCenter"))}</p>
      <div class="channel-list">${statusPill(t("common.local"), "info")}</div>
    </div>`;
}

function renderDropZones() {
  const sharing = shareSettings(localInfo.share_settings);
  const mode = effectiveInputMode(sharing);
  for (const position of positions) {
    const zone = document.querySelector(`[data-position="${position}"]`);
    if (!zone) continue;
    // Rendered content replaces the placeholder; the key would overwrite it.
    zone.removeAttribute("data-i18n");
    const deviceId = assignments[position];
    const peer = peers.find((item) => item.device_id === deviceId);
    if (!peer) {
      zone.className = "drop-zone empty";
      zone.innerHTML = escapeHtml(t("layout.dropPosition", { position: positionLabel(position) }));
      continue;
    }
    zone.className = "drop-zone";
    zone.innerHTML = `
      <div class="layout-card" draggable="true" data-layout-device="${escapeHtml(peer.device_id)}">
        <p class="layout-card-title">${escapeHtml(peer.device_name)}</p>
        <p class="layout-card-meta">${escapeHtml(t("layout.clientPosition", { position: positionLabel(position) }))}</p>
        <div class="channel-list">${inputChannelChip(mode)}</div>
      </div>`;
  }
}

function renderDevices() {
  const container = $("layout-devices");
  if (!container) return;
  if (peers.length === 0) {
    container.innerHTML = emptyState(t("layout.noAvailable"));
    return;
  }

  const sharing = shareSettings(localInfo.share_settings);
  const mode = effectiveInputMode(sharing);
  container.innerHTML = peers.map((peer) => {
    const assignedPosition = Object.entries(assignments).find(([, id]) => id === peer.device_id)?.[0];
    const connected = activeDeviceIds.has(String(peer.device_id ?? ""));
    const actionsHtml = statusPill(
      assignedPosition ? positionLabel(assignedPosition) : (connected ? t("common.connected") : t("common.available")),
      assignedPosition || connected ? "good" : "info"
    );
    const footerHtml = `<div class="channel-list">${inputChannelChip(mode)}</div>`;
    return renderDeviceCard({
      name: peer.device_name,
      meta: assignedPosition ? positionLabel(assignedPosition) : t("layout.unplaced"),
      actionsHtml,
      footerHtml,
      extraAttrs: `draggable="true" data-layout-device="${escapeHtml(peer.device_id)}"`
    });
  }).join("");
}

function renderInspector() {
  const inspector = $("layout-inspector");
  if (!inspector) return;
  const peer = peers.find((item) => item.device_id === selectedDeviceId) ?? peers[0];
  if (!peer) {
    inspector.innerHTML = `<p class="status-line">${escapeHtml(t("layout.noSelected"))}</p>`;
    return;
  }

  const assignedPosition = Object.entries(assignments).find(([, id]) => id === peer.device_id)?.[0];
  const sharing = shareSettings(localInfo.share_settings);
  const mode = effectiveInputMode(sharing);
  const controlDisabled = !activeDeviceIds.has(String(peer.device_id ?? "")) || sharing.pauseAll || mode === "off";
  inspector.innerHTML = `
    <p class="eyebrow">${escapeHtml(t("settings.device"))}</p>
    <h3 class="device-name truncate">${escapeHtml(peer.device_name)}</h3>
    <p class="device-meta mono">${escapeHtml(peer.device_id)}</p>
    <div class="button-row" style="margin-top: 14px;">
      ${positions.map((position) => `<button data-place="${position}" data-device="${escapeHtml(peer.device_id)}" class="button ${assignedPosition === position ? "primary" : ""}">${escapeHtml(positionLabel(position))}</button>`).join("")}
    </div>
    <div class="button-row" style="margin-top: 10px;">
      <button data-control-target="${escapeHtml(peer.device_id)}" class="button primary" ${controlDisabled ? "disabled" : ""}>${escapeHtml(t("common.control"))}</button>
      <button data-clear-device="${escapeHtml(peer.device_id)}" class="button ghost">${escapeHtml(t("common.clear"))}</button>
    </div>`;
}

function assignDevice(deviceId, position) {
  if (!peers.some((peer) => peer.device_id === deviceId)) return;
  for (const key of positions) {
    if (assignments[key] === deviceId || key === position) delete assignments[key];
  }
  assignments[position] = deviceId;
  selectedDeviceId = deviceId;
  dirty = true;
  renderLayout();
}

function clearDevice(deviceId) {
  for (const key of positions) {
    if (assignments[key] === deviceId) delete assignments[key];
  }
  dirty = true;
  renderLayout();
}

function autoLayout() {
  if (!localInfo) return;
  assignments = {};
  if (peers[0]) assignments.right = peers[0].device_id;
  if (peers[1]) assignments.left = peers[1].device_id;
  if (peers[2]) assignments.top = peers[2].device_id;
  if (peers[3]) assignments.bottom = peers[3].device_id;
  dirty = true;
  renderLayout();
}

function layoutPayload() {
  const existingById = new Map(
    (localInfo.screen_layouts ?? []).map((item) => [item.device_id, item])
  );
  const localExisting = existingById.get(localInfo.device.device_id);
  const layouts = [{
    device_id: localInfo.device.device_id,
    device_name: localInfo.device.device_name,
    position: "center",
    width: localExisting?.width ?? 1920,
    height: localExisting?.height ?? 1080,
    dpi_scale: localExisting?.dpi_scale ?? 1,
    is_primary: true
  }];

  for (const [position, deviceId] of Object.entries(assignments)) {
    const peer = peers.find((item) => item.device_id === deviceId);
    if (!peer) continue;
    const existing = existingById.get(peer.device_id);
    layouts.push({
      device_id: peer.device_id,
      device_name: peer.device_name,
      position,
      width: existing?.width ?? 1920,
      height: existing?.height ?? 1080,
      dpi_scale: existing?.dpi_scale ?? 1,
      is_primary: false
    });
  }
  return layouts;
}

async function saveLayout() {
  if (!localInfo) return;
  const saveBtn = $("save-layout");
  if (saveBtn) saveBtn.disabled = true;
  try {
    await invoke("update_screen_layouts", { layouts: layoutPayload() });
    dirty = false;
    showToast(t("layout.saved"));
    await refreshNow({ forceNotify: true });
  } catch (error) {
    showToast(t("common.failed", { error }), "danger");
  } finally {
    if (saveBtn && saveBtn.isConnected) saveBtn.disabled = false;
  }
}
