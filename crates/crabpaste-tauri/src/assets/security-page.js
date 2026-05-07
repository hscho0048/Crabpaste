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

  initShell({ activePage: "security", footer: "pair" });

  async function loadTrustedDevices() {
    const container = $("trusted-devices");

    try {
      const peers = await invoke("get_peers");
      if (peers.length === 0) {
        container.innerHTML = '<div class="empty-state">No trusted devices.</div>';
        return;
      }

      container.innerHTML = peers.map((peer) => {
        const deviceId = String(peer.device_id ?? "");
        const sharing = shareSettings(peer.share_settings);
        const mode = effectiveInputMode(sharing);
        return `
          <article class="device-card">
            <div class="device-row">
              <div class="device-main">
                <span class="device-icon" aria-hidden="true"></span>
                <div>
                  <h3 class="device-name">${escapeHtml(peer.device_name)}</h3>
                  <p class="device-meta mono">${escapeHtml(deviceId)}</p>
                </div>
              </div>
              ${statusPill("Trusted", "good")}
            </div>
            <div class="channel-list">
              ${channelPill("Clipboard", sharing.shareClipboard)}
              <span class="channel ${mode === "off" ? "" : "on"}">Input ${escapeHtml(inputModeLabel(mode))}</span>
            </div>
            <div class="button-row" style="margin-top: 14px;">
              <button data-remove-peer="${escapeHtml(deviceId)}" class="button danger">Revoke</button>
            </div>
          </article>`;
      }).join("");
    } catch (error) {
      console.error(error);
      container.innerHTML = '<div class="empty-state">Failed to load trusted devices.</div>';
    }
  }

  async function removePeer(deviceId) {
    if (!confirm("Revoke this device?")) return;

    try {
      await invoke("remove_peer", { deviceId });
      await Promise.all([loadTrustedDevices(), loadShellStatus()]);
    } catch (error) {
      alert(`Failed: ${error}`);
    }
  }

  async function generateCode() {
    try {
      const response = await invoke("generate_pair_code", { ttlSecs: 300 });
      $("pair-code-text").textContent = response.code;
      $("pair-code-display").classList.remove("hidden");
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
      await loadTrustedDevices();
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

  document.addEventListener("crabpaste:open-pair-modal", openPairModal);
  document.addEventListener("click", (event) => {
    const removeButton = event.target.closest("[data-remove-peer]");
    if (removeButton) removePeer(removeButton.dataset.removePeer);
  });

  $("open-pair").addEventListener("click", openPairModal);
  $("generate-code").addEventListener("click", generateCode);
  $("do-pair").addEventListener("click", doPair);
  $("close-pair-modal").addEventListener("click", closePairModal);

  loadTrustedDevices();
  setInterval(loadTrustedDevices, 3000);
})();
