(() => {
  const {
    $,
    effectiveInputMode,
    escapeHtml,
    initShell,
    inputModeLabel,
    invoke,
    loadShellStatus,
    shareSettings,
    statusPill
  } = window.CrabpasteUI;

  const positions = ["top", "left", "right", "bottom"];
  let localInfo = null;
  let peers = [];
  let assignments = {};
  let selectedDeviceId = null;
  let dirty = false;

  initShell({ activePage: "layout" });

  async function loadLayout() {
    try {
      [localInfo, peers] = await Promise.all([invoke("get_info"), invoke("get_peers")]);
      assignments = {};
      for (const layout of localInfo.screen_layouts ?? []) {
        if (layout.device_id !== localInfo.device.device_id && layout.position !== "center") {
          assignments[layout.position] = layout.device_id;
        }
      }
      dirty = false;
      if (!selectedDeviceId && peers[0]) selectedDeviceId = peers[0].device_id;
      renderLayout();
    } catch (error) {
      console.error(error);
      $("layout-summary").textContent = "Failed to load layout.";
    }
  }

  function renderLayout() {
    $("layout-summary").textContent = `${localInfo.device.device_name} is the host. ${Object.keys(assignments).length} remote position set.`;
    renderHost();
    renderDropZones();
    renderDevices();
    renderInspector();
  }

  function renderHost() {
    $("host-zone").innerHTML = `
      <div class="layout-card host">
        <p class="layout-card-title">${escapeHtml(localInfo.device.device_name)}</p>
        <p class="layout-card-meta">Host - center</p>
        <div class="channel-list">${statusPill("Local", "info")}</div>
      </div>`;
  }

  function renderDropZones() {
    for (const position of positions) {
      const zone = document.querySelector(`[data-position="${position}"]`);
      const deviceId = assignments[position];
      const peer = peers.find((item) => item.device_id === deviceId);
      if (!peer) {
        zone.className = "drop-zone empty";
        zone.innerHTML = position[0].toUpperCase() + position.slice(1);
        continue;
      }

      const sharing = shareSettings(localInfo.share_settings);
      const mode = effectiveInputMode(sharing);
      zone.className = "drop-zone";
      zone.innerHTML = `
        <div class="layout-card" draggable="true" data-layout-device="${escapeHtml(peer.device_id)}">
          <p class="layout-card-title">${escapeHtml(peer.device_name)}</p>
          <p class="layout-card-meta">Client - ${escapeHtml(position)}</p>
          <div class="channel-list">
            <span class="channel ${mode === "off" ? "" : "on"}">Input ${escapeHtml(inputModeLabel(mode))}</span>
          </div>
        </div>`;
    }
  }

  function renderDevices() {
    const container = $("layout-devices");
    if (peers.length === 0) {
      container.innerHTML = `<div class="empty-state">Pair a device first.</div>`;
      return;
    }

    container.innerHTML = peers.map((peer) => {
      const assignedPosition = Object.entries(assignments).find(([, id]) => id === peer.device_id)?.[0];
      const sharing = shareSettings(localInfo.share_settings);
      const mode = effectiveInputMode(sharing);
      return `
        <article class="device-card" draggable="true" data-layout-device="${escapeHtml(peer.device_id)}">
          <div class="device-row">
            <div class="device-main">
              <span class="device-icon" aria-hidden="true"></span>
              <div>
                <h3 class="device-name">${escapeHtml(peer.device_name)}</h3>
                <p class="device-meta">${escapeHtml(assignedPosition ?? "unplaced")}</p>
              </div>
            </div>
            ${statusPill(assignedPosition ?? "Ready", assignedPosition ? "good" : "info")}
          </div>
          <div class="channel-list">
            <span class="channel ${mode === "off" ? "" : "on"}">Input ${escapeHtml(inputModeLabel(mode))}</span>
          </div>
        </article>`;
    }).join("");
  }

  function renderInspector() {
    const peer = peers.find((item) => item.device_id === selectedDeviceId) ?? peers[0];
    if (!peer) {
      $("layout-inspector").innerHTML = `<p class="status-line">No device selected.</p>`;
      return;
    }

    const assignedPosition = Object.entries(assignments).find(([, id]) => id === peer.device_id)?.[0];
    $("layout-inspector").innerHTML = `
      <p class="eyebrow">Device</p>
      <h3 class="device-name">${escapeHtml(peer.device_name)}</h3>
      <p class="device-meta mono">${escapeHtml(peer.device_id)}</p>
      <div class="button-row" style="margin-top: 14px;">
        ${positions.map((position) => `<button data-place="${position}" data-device="${escapeHtml(peer.device_id)}" class="button ${assignedPosition === position ? "primary" : ""}">${position}</button>`).join("")}
      </div>
      <div class="button-row" style="margin-top: 10px;">
        <button data-control-target="${escapeHtml(peer.device_id)}" class="button primary">Control</button>
        <button data-clear-device="${escapeHtml(peer.device_id)}" class="button ghost">Clear</button>
      </div>`;
  }

  function assignDevice(deviceId, position) {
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
    assignments = {};
    if (peers[0]) assignments.right = peers[0].device_id;
    if (peers[1]) assignments.left = peers[1].device_id;
    if (peers[2]) assignments.top = peers[2].device_id;
    if (peers[3]) assignments.bottom = peers[3].device_id;
    dirty = true;
    renderLayout();
  }

  function layoutPayload() {
    const layouts = [{
      device_id: localInfo.device.device_id,
      device_name: localInfo.device.device_name,
      position: "center",
      width: 1920,
      height: 1080,
      dpi_scale: 1,
      is_primary: true
    }];

    for (const [position, deviceId] of Object.entries(assignments)) {
      const peer = peers.find((item) => item.device_id === deviceId);
      if (!peer) continue;
      layouts.push({
        device_id: peer.device_id,
        device_name: peer.device_name,
        position,
        width: 1920,
        height: 1080,
        dpi_scale: 1,
        is_primary: false
      });
    }
    return layouts;
  }

  async function saveLayout() {
    try {
      await invoke("update_screen_layouts", { layouts: layoutPayload() });
      $("layout-summary").textContent = "Layout saved.";
      dirty = false;
      await loadShellStatus();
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

  document.addEventListener("dragstart", (event) => {
    const card = event.target.closest("[data-layout-device]");
    if (!card) return;
    event.dataTransfer.setData("text/plain", card.dataset.layoutDevice);
    selectedDeviceId = card.dataset.layoutDevice;
  });

  document.addEventListener("dragover", (event) => {
    const zone = event.target.closest("[data-position]");
    if (!zone) return;
    event.preventDefault();
    zone.classList.add("drag-over");
  });

  document.addEventListener("dragleave", (event) => {
    event.target.closest("[data-position]")?.classList.remove("drag-over");
  });

  document.addEventListener("drop", (event) => {
    const zone = event.target.closest("[data-position]");
    if (!zone) return;
    event.preventDefault();
    zone.classList.remove("drag-over");
    const deviceId = event.dataTransfer.getData("text/plain");
    if (deviceId) assignDevice(deviceId, zone.dataset.position);
  });

  document.addEventListener("click", (event) => {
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
      return;
    }

    const target = event.target.closest("[data-control-target]");
    if (target) {
      setControlTarget(target.dataset.controlTarget);
    }
  });

  $("auto-layout").addEventListener("click", autoLayout);
  $("save-layout").addEventListener("click", saveLayout);
  loadLayout();
  setInterval(() => {
    if (!dirty) loadLayout();
  }, 8000);
})();
