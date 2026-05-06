(() => {
  const { $, escapeHtml, initShell, invoke } = window.CrabpasteUI;
  let countdownTimer = null;

  initShell({ activePage: "devices", footer: "pair" });

  function discoveredAddress(device) {
    return `${device.addresses?.[0] ?? device.host}:${device.port}`;
  }

  async function refreshAll() {
    await loadInfo();
    await loadPairedDevices();
    await loadDiscoveredDevices();
  }

  async function loadInfo() {
    try {
      const info = await invoke("get_info");
      $("my-address").textContent = info.bind_addr;
    } catch (error) {
      console.error(error);
    }
  }

  async function loadPairedDevices() {
    const container = $("paired-devices");

    try {
      const peers = await invoke("get_peers");
      if (peers.length === 0) {
        container.innerHTML = '<p class="text-slate-500 text-sm font-label">No paired devices. Click "Pair New Device" to get started.</p>';
        return;
      }

      container.innerHTML = peers.map((peer) => {
        const deviceId = String(peer.device_id ?? "");
        return `
          <div class="glass-card rounded-2xl p-5 border border-primary-container/20">
            <div class="flex justify-between items-start">
              <div class="flex items-center gap-4">
                <div class="w-12 h-12 rounded-xl bg-primary-container/10 flex items-center justify-center border border-primary-container/20">
                  <span class="material-symbols-outlined text-primary-container">monitor</span>
                </div>
                <div>
                  <h3 class="font-headline font-bold text-on-surface">${escapeHtml(peer.device_name)}</h3>
                  <p class="font-label text-[10px] text-outline mt-1">ID: ${escapeHtml(deviceId.substring(0, 8))}...</p>
                </div>
              </div>
              <button data-remove-peer="${escapeHtml(deviceId)}" class="px-4 py-2 rounded-lg bg-surface-container-highest text-error font-label text-[10px] uppercase tracking-widest font-bold hover:bg-error/10 transition-colors">
                Remove
              </button>
            </div>
          </div>`;
      }).join("");
    } catch (error) {
      console.error(error);
      container.innerHTML = '<p class="text-red-400 text-sm font-label">Failed to load devices.</p>';
    }
  }

  async function loadDiscoveredDevices() {
    const container = $("discovered-devices");

    try {
      const devices = await invoke("get_discovered");
      if (devices.length === 0) {
        container.innerHTML = '<p class="text-slate-500 text-sm font-label">No devices found nearby.</p>';
        return;
      }

      container.innerHTML = devices.map((device) => {
        const address = discoveredAddress(device);
        return `
          <div class="rounded-2xl p-4 bg-surface-container hover:bg-surface-container-high transition-all duration-300">
            <div class="flex justify-between items-center">
              <div class="flex items-center gap-4">
                <div class="w-10 h-10 rounded-xl bg-surface-container-highest flex items-center justify-center">
                  <span class="material-symbols-outlined text-outline">laptop_mac</span>
                </div>
                <div>
                  <h3 class="font-headline font-bold text-on-surface text-sm">${escapeHtml(device.device_name)}</h3>
                  <p class="font-label text-[10px] text-outline/60 uppercase tracking-tighter mt-0.5">${escapeHtml(address)}</p>
                </div>
              </div>
              <button data-pair-target="${escapeHtml(address)}" class="px-4 py-2 rounded-lg border border-outline-variant text-on-surface-variant font-label text-[10px] uppercase tracking-widest font-bold hover:bg-primary-container hover:text-on-primary-container hover:border-transparent transition-all">
                Select
              </button>
            </div>
          </div>`;
      }).join("");
    } catch (error) {
      console.error(error);
      container.innerHTML = '<p class="text-red-400 text-sm font-label">Failed to scan.</p>';
    }
  }

  async function removePeer(deviceId) {
    try {
      await invoke("remove_peer", { deviceId });
      await loadPairedDevices();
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
          $("pair-code-display").classList.add("hidden");
          return;
        }

        $("pair-code-expiry").textContent = `Expires in ${remaining}s`;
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
      status.textContent = `Paired with ${name}!`;
      await loadPairedDevices();
    } catch (error) {
      status.textContent = `Failed: ${error}`;
    }
  }

  function setTarget(target) {
    openPairModal();
    $("pair-target").value = target;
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
    if (removeButton) {
      removePeer(removeButton.dataset.removePeer);
      return;
    }

    const targetButton = event.target.closest("[data-pair-target]");
    if (targetButton) {
      setTarget(targetButton.dataset.pairTarget);
    }
  });

  $("refresh-devices").addEventListener("click", refreshAll);
  $("generate-code").addEventListener("click", generateCode);
  $("do-pair").addEventListener("click", doPair);
  $("close-pair-modal").addEventListener("click", closePairModal);

  refreshAll();
  setInterval(refreshAll, 3000);
})();
