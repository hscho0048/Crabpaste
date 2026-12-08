import { invoke } from "../api.js";
import {
  copyAddressToClipboard,
  emptyState,
  generatePairCode,
  renderDeviceCard,
  statusPill,
  syncPairingCodeDisplay
} from "../components/ui.js";
import { t } from "../i18n.js";
import { refreshNow } from "../store.js";
import { $, discoveredAddress, escapeHtml, localShareAddress } from "../utils.js";

let latestAddress = "";
let clickHandler = null;

export function mount(container, { params }) {
  container.innerHTML = `
    <div class="page-header">
      <div>
        <h1 class="page-title" data-i18n="nav.pairing">Pairing</h1>
        <p class="page-meta" id="pairing-device">${t("common.loading")}</p>
      </div>
      <div class="button-row">
        <button id="refresh-pairing" class="button" data-i18n="common.refresh">Refresh</button>
        <a class="button" href="#devices" data-i18n="nav.devices">Devices</a>
      </div>
    </div>

    <div class="segmented pairing-tabs" role="tablist">
      <button class="segmented-option active" data-tab="connect" type="button" data-i18n="pairing.connect">Connect</button>
      <button class="segmented-option" data-tab="receive" type="button" data-i18n="pairing.receive">Receive</button>
    </div>

    <section id="tab-receive" class="hidden">
      <div class="split">
        <article class="pair-card">
          <div class="device-row">
            <div>
              <p class="eyebrow" data-i18n="dashboard.pairCode">Pairing code</p>
              <p id="pair-code-text" class="pair-code">------</p>
              <p id="pair-code-expiry" class="status-line" data-i18n="pairing.generateFirst">Generate a code before pairing.</p>
            </div>
            <button id="generate-code" class="button primary" data-i18n="dashboard.generateCode">Generate code</button>
          </div>
        </article>
        <aside class="tool-panel address-panel">
          <p class="eyebrow" data-i18n="pairing.addressEyebrow">This PC address</p>
          <div class="copy-line">
            <span id="my-address" class="mono truncate">-</span>
            <button id="copy-address" class="button ghost" data-i18n="common.copy">Copy</button>
          </div>
          <p id="receive-status" class="status-line"></p>
        </aside>
      </div>
    </section>

    <section id="tab-connect">
      <div class="split">
        <section>
          <h2 class="section-heading" data-i18n="pairing.nearbyDevices">Nearby devices</h2>
          <div id="discovered-devices" class="grid"></div>
        </section>
        <aside>
          <h2 class="section-heading" data-i18n="pairing.manualConnect">Manual connect</h2>
          <div class="tool-panel panel-padded-lg">
            <div class="grid">
              <div class="field">
                <label for="pair-target" data-i18n="pairing.target">Target</label>
                <input id="pair-target" class="input" type="text" placeholder="IP:port or device name" data-i18n-placeholder="pairing.targetPlaceholder"/>
              </div>
              <div class="field">
                <label for="pair-code-input" data-i18n="pairing.code">Code</label>
                <input id="pair-code-input" class="input mono" type="text" placeholder="6 digits" data-i18n-placeholder="pairing.codePlaceholder"/>
              </div>
              <button id="do-pair" class="button primary" data-i18n="common.pair">Pair</button>
              <p id="pair-status" class="status-line"></p>
            </div>
          </div>
        </aside>
      </div>
    </section>`;

  syncPairingCodeDisplay();
  const initialTarget = params?.get("target");
  if (initialTarget) {
    $("pair-target").value = initialTarget;
    setTab("connect");
  }

  $("generate-code")?.addEventListener("click", () => generatePairCode($("generate-code")));
  $("do-pair")?.addEventListener("click", doPair);
  $("copy-address")?.addEventListener("click", () =>
    copyAddressToClipboard(latestAddress, $("copy-address"), $("receive-status"))
  );
  $("refresh-pairing")?.addEventListener("click", () => refreshNow({ forceNotify: true }));

  clickHandler = (event) => {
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
  const container = $("discovered-devices");
  if (!container) return;

  if (snapshot.error) {
    $("receive-status").textContent = t("common.failed", { error: snapshot.error });
    container.innerHTML = emptyState(t("devices.failedAvailable"));
    return;
  }

  if (snapshot.info) {
    const info = snapshot.info;
    latestAddress = localShareAddress(info);
    $("pairing-device").textContent = `${info.device.device_name} - ${info.bind_addr}`;
    $("my-address").textContent = latestAddress;
    $("receive-status").textContent = "";
  }

  const devices = snapshot.discovered ?? [];
  if (devices.length === 0) {
    container.innerHTML = emptyState(t("pairing.noNearby"));
    return;
  }

  container.innerHTML = devices.map((device) => {
    const address = discoveredAddress(device);
    const actionsHtml = `
      ${statusPill(t("common.nearby"), "info")}
      <button data-use-address="${escapeHtml(address)}" class="button primary">${escapeHtml(t("pairing.use"))}</button>`;
    return renderDeviceCard({ name: device.device_name, meta: address, actionsHtml });
  }).join("");
}

function setTab(tab) {
  document.querySelectorAll("[data-tab]").forEach((button) => {
    button.classList.toggle("active", button.dataset.tab === tab);
  });
  $("tab-receive")?.classList.toggle("hidden", tab !== "receive");
  $("tab-connect")?.classList.toggle("hidden", tab !== "connect");
}

async function doPair() {
  const target = $("pair-target").value.trim();
  const code = $("pair-code-input").value.trim().replace(/\s/g, "");
  const status = $("pair-status");

  if (!target || !code) {
    status.textContent = t("pairing.enterTargetAndCode");
    return;
  }

  const pairBtn = $("do-pair");
  if (pairBtn) pairBtn.disabled = true;
  status.textContent = t("pairing.pairing");
  try {
    const name = await invoke("pair_outbound", { target, code });
    status.textContent = t("pairing.pairedWith", { name });
    await refreshNow({ forceNotify: true });
  } catch (error) {
    status.textContent = t("common.failed", { error });
  } finally {
    if (pairBtn && pairBtn.isConnected) pairBtn.disabled = false;
  }
}
