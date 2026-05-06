(() => {
  const { $, escapeHtml, initShell, invoke } = window.CrabpasteUI;

  initShell({ activePage: "security", footer: "pair" });

  async function loadTrustedDevices() {
    const container = $("trusted-devices");

    try {
      const peers = await invoke("get_peers");
      if (peers.length === 0) {
        container.innerHTML = '<p class="text-slate-500 font-label text-sm md:col-span-2">No trusted devices yet.</p>';
        return;
      }

      container.innerHTML = peers.map((peer) => {
        const deviceId = String(peer.device_id ?? "");
        const imageStatus = peer.supports_images ? "Images on" : "Text only";
        return `
          <div class="glass-card rounded-2xl p-5 border border-white/10 relative overflow-hidden">
            <div class="flex items-start justify-between gap-3 mb-4">
              <div class="w-12 h-12 rounded-xl bg-surface-container-highest flex items-center justify-center border border-white/10 shrink-0">
                <span class="material-symbols-outlined text-2xl text-primary">monitor</span>
              </div>
              <span class="px-2 py-1 bg-tertiary/10 rounded-lg text-[10px] font-label text-tertiary uppercase font-bold tracking-widest">Trusted</span>
            </div>
            <h4 class="font-headline font-bold text-base text-white">${escapeHtml(peer.device_name)}</h4>
            <p class="text-xs text-slate-400 font-label mt-1 uppercase tracking-wider">Port ${escapeHtml(peer.port)} - ${imageStatus}</p>
            <p class="text-[10px] text-slate-500 font-mono mt-1">${escapeHtml(deviceId.substring(0, 16))}...</p>
            <div class="mt-4">
              <button data-remove-peer="${escapeHtml(deviceId)}" class="w-full bg-error-container/20 text-error text-xs font-bold py-2 rounded-xl border border-error/10 hover:bg-error-container/40 transition-colors">Revoke Access</button>
            </div>
          </div>`;
      }).join("");
    } catch (error) {
      console.error(error);
      container.innerHTML = '<p class="text-red-400 font-label text-sm md:col-span-2">Failed to load.</p>';
    }
  }

  async function removePeer(deviceId) {
    if (!confirm("Remove this device?")) return;

    try {
      await invoke("remove_peer", { deviceId });
      await loadTrustedDevices();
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
      status.textContent = `Paired with ${name}!`;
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

  $("generate-code").addEventListener("click", generateCode);
  $("do-pair").addEventListener("click", doPair);
  $("close-pair-modal").addEventListener("click", closePairModal);

  loadTrustedDevices();
  setInterval(loadTrustedDevices, 3000);
})();
