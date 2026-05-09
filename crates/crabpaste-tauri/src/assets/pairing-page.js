(() => {
  const {
    $,
    escapeHtml,
    initShell,
    invoke,
    loadShellStatus,
    statusPill,
    t
  } = window.CrabpasteUI;

  let countdownTimer = null;
  let latestAddress = "";

  initShell({ activePage: "pairing" });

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

  async function refreshPairing() {
    await Promise.all([loadInfo(), loadDiscoveredDevices(), loadShellStatus()]);
  }

  async function loadInfo() {
    try {
      const info = await invoke("get_info");
      const host = info.device?.advertised_address || info.bind_addr?.split(":")[0] || "127.0.0.1";
      latestAddress = formatHostPort(host, info.device.listen_port);
      $("pairing-device").textContent = `${info.device.device_name} - ${info.bind_addr}`;
      $("my-address").textContent = latestAddress;
    } catch (error) {
      $("receive-status").textContent = t("common.failed", { error });
    }
  }

  async function loadDiscoveredDevices() {
    const container = $("discovered-devices");
    try {
      const devices = await invoke("get_discovered");
      if (devices.length === 0) {
        container.innerHTML = `<div class="empty-state">${escapeHtml(t("pairing.noNearby"))}</div>`;
        return;
      }

      container.innerHTML = devices.map((device) => {
        const address = formatHostPort(preferredAddress(device.addresses) || device.host, device.port);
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
                ${statusPill(t("common.nearby"), "info")}
                <button data-use-address="${escapeHtml(address)}" class="button primary">${escapeHtml(t("pairing.use"))}</button>
              </div>
            </div>
          </article>`;
      }).join("");
    } catch (error) {
      container.innerHTML = `<div class="empty-state">${escapeHtml(t("devices.failedAvailable"))}</div>`;
      console.error(error);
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

  async function doPair() {
    const target = $("pair-target").value.trim();
    const code = $("pair-code-input").value.trim().replace(/\s/g, "");
    const status = $("pair-status");

    if (!target || !code) {
      status.textContent = t("pairing.enterTargetAndCode");
      return;
    }

    status.textContent = t("pairing.pairing");
    try {
      const name = await invoke("pair_outbound", { target, code });
      status.textContent = t("pairing.pairedWith", { name });
      await Promise.all([loadDiscoveredDevices(), loadShellStatus()]);
    } catch (error) {
      status.textContent = t("common.failed", { error });
    }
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
      $("receive-status").textContent = t("common.copyFailed");
    }
  }

  function setTab(tab) {
    document.querySelectorAll("[data-tab]").forEach((button) => {
      button.classList.toggle("active", button.dataset.tab === tab);
    });
    $("tab-receive").classList.toggle("hidden", tab !== "receive");
    $("tab-connect").classList.toggle("hidden", tab !== "connect");
  }

  function applyInitialTarget() {
    const target = new URLSearchParams(window.location.search).get("target");
    if (!target) return;
    $("pair-target").value = target;
    setTab("connect");
  }

  document.addEventListener("click", (event) => {
    const tab = event.target.closest("[data-tab]");
    if (tab) {
      setTab(tab.dataset.tab);
      return;
    }

    const useAddress = event.target.closest("[data-use-address]");
    if (useAddress) {
      $("pair-target").value = useAddress.dataset.useAddress;
      setTab("connect");
    }
  });

  $("generate-code").addEventListener("click", generateCode);
  $("do-pair").addEventListener("click", doPair);
  $("copy-address").addEventListener("click", copyAddress);
  $("refresh-pairing").addEventListener("click", refreshPairing);

  applyInitialTarget();
  refreshPairing();
  setInterval(refreshPairing, 3000);
})();
