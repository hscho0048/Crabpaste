import { invoke } from "../api.js";
import { t } from "../i18n.js";
import { refresh } from "../store.js";
import { $, attempt, discoveredAddress, escapeHtml, explain, h, ownAddress, setHtml, showToast } from "../utils.js";

const CODE_LENGTH = 6;
const CODE_LIFETIME_S = 300;

let latest = null;
/** Outlives a visit to another page: the code stays valid meanwhile. */
let code = null;
let countdown = null;
let connecting = false;

export function mount(view) {
  view.innerHTML = `
    <div class="columns">
      <section class="panel">
        <h1>${h("connect.title")}</h1>
        <p>${h("connect.hint")}</p>
        <div id="nearby"></div>
        <form id="connect-form">
          <label for="target">${h("connect.address")}</label>
          <input id="target" class="input" autocomplete="off" spellcheck="false" placeholder="${h("connect.addressPlaceholder")}"/>
          <label for="code">${h("connect.code")}</label>
          <input id="code" class="input code-input" inputmode="numeric" autocomplete="off" maxlength="7" placeholder="000 000"/>
          <button id="connect" class="button primary">${h("connect.connect")}</button>
          <p id="connect-problem" class="problem" role="alert"></p>
        </form>
      </section>
      <section class="panel">
        <h1>${h("receive.title")}</h1>
        <div id="own-code" class="own-code"></div>
        <button id="make-code" class="button"></button>
        <dl class="facts">
          <dt>${h("receive.address")}</dt>
          <dd><code id="own-address"></code><button id="copy-address" class="button small">${h("receive.copy")}</button></dd>
        </dl>
      </section>
    </div>
    <section class="saved">
      <h2>${h("saved.title")}</h2>
      <div id="saved"></div>
    </section>`;

  $("nearby").addEventListener("click", (event) => {
    const choice = event.target.closest("[data-address]");
    if (!choice) return;
    $("target").value = choice.dataset.address;
    markChoice();
    $("code").focus();
  });
  $("target").addEventListener("input", markChoice);
  $("code").addEventListener("input", () => {
    const digits = $("code").value.replace(/\D/g, "").slice(0, CODE_LENGTH);
    $("code").value = spaced(digits);
    if (digits.length === CODE_LENGTH && $("target").value.trim()) connect();
  });
  $("connect-form").addEventListener("submit", (event) => {
    event.preventDefault();
    connect();
  });
  $("make-code").addEventListener("click", makeCode);
  $("copy-address").addEventListener("click", () => attempt(async () => {
    await navigator.clipboard.writeText($("own-address").textContent);
    showToast(t("receive.copied"));
  }));
  $("saved").addEventListener("click", onSavedClick);
  renderCode();
}

export function render(snapshot) {
  latest = snapshot;
  $("own-address").textContent = ownAddress(snapshot);

  const connected = new Set(snapshot.peers.filter((peer) => peer.connected).map((peer) => peer.device_id));
  const nearby = snapshot.discovered.filter((device) =>
    device.device_id !== snapshot.device.device_id && !connected.has(device.device_id));
  setHtml($("nearby"), nearby.length === 0
    ? `<p class="empty">${h("connect.searching")}</p>`
    : `<ul class="choices">${nearby.map((device) => {
        const address = discoveredAddress(device);
        return `<li><button class="choice" type="button" data-address="${escapeHtml(address)}">
          <strong class="truncate">${escapeHtml(device.device_name)}</strong><small>${escapeHtml(address)}</small></button></li>`;
      }).join("")}</ul>`);
  markChoice();

  setHtml($("saved"), snapshot.peers.length === 0
    ? `<p class="empty">${h("saved.empty")}</p>`
    : `<ul class="rows">${snapshot.peers.map(savedRow).join("")}</ul>`);
}

function savedRow(peer) {
  const id = escapeHtml(peer.device_id);
  const status = peer.connected ? "device.connected" : peer.needs_pairing ? "device.pairAgain" : "device.offline";
  return `
    <li>
      <span class="dot ${peer.connected ? "on" : ""}"></span>
      <div class="row-text"><strong class="truncate">${escapeHtml(peer.device_name)}</strong><small>${h(status)}</small></div>
      <button class="button" data-control="${id}" ${peer.connected ? "" : "disabled"}>${h("map.control")}</button>
      <button class="button danger" data-remove="${id}">${h("saved.remove")}</button>
    </li>`;
}

function markChoice() {
  const target = $("target").value.trim();
  for (const choice of $("nearby").querySelectorAll(".choice")) {
    choice.setAttribute("aria-pressed", String(choice.dataset.address === target));
  }
}

async function connect() {
  const target = $("target").value.trim();
  const digits = $("code").value.replace(/\D/g, "");
  const problem = $("connect-problem");
  if (connecting) return;
  if (!target || digits.length !== CODE_LENGTH) {
    problem.textContent = t(target ? "connect.needCode" : "connect.needTarget");
    return;
  }
  connecting = true;
  $("connect").disabled = true;
  problem.textContent = "";
  try {
    const name = await invoke("pair_outbound", { target, code: digits });
    showToast(t("connect.done", { name }));
    await refresh();
    location.hash = "#home";
  } catch (error) {
    if (problem.isConnected) {
      problem.textContent = explain(error);
      $("code").value = "";
      $("code").focus();
    } else {
      showToast(explain(error), true);
    }
  } finally {
    connecting = false;
    const button = $("connect");
    if (button) button.disabled = false;
  }
}

function makeCode() {
  attempt(async () => {
    const response = await invoke("generate_pair_code", { ttlSecs: CODE_LIFETIME_S });
    code = { digits: response.code, expiresAt: response.expires_at_epoch_s };
    renderCode();
  });
}

function renderCode() {
  clearInterval(countdown);
  const box = $("own-code");
  if (!box) return;
  const left = code ? code.expiresAt - Math.floor(Date.now() / 1000) : 0;
  $("make-code").textContent = t(left > 0 ? "receive.newCode" : "receive.makeCode");
  if (left <= 0) {
    code = null;
    setHtml(box, "");
    return;
  }
  const time = `${Math.floor(left / 60)}:${String(left % 60).padStart(2, "0")}`;
  setHtml(box, `<output>${escapeHtml(spaced(code.digits))}</output><small>${h("receive.expires", { time })}</small>`);
  countdown = setInterval(renderCode, 1000);
}

function spaced(digits) {
  return digits.length > 3 ? `${digits.slice(0, 3)} ${digits.slice(3)}` : digits;
}

function onSavedClick(event) {
  const button = event.target.closest("button");
  if (!button) return;
  if (button.dataset.control) {
    attempt(async () => {
      await invoke("set_control_target", { deviceId: button.dataset.control });
      await refresh();
    });
  } else if (button.classList.contains("armed")) {
    attempt(async () => {
      await invoke("remove_peer", { deviceId: button.dataset.remove });
      await refresh();
    });
  } else {
    // Asks in place: the second press within a few seconds removes it.
    const name = latest.peers.find((peer) => peer.device_id === button.dataset.remove)?.device_name;
    button.classList.add("armed");
    button.textContent = t("saved.removeSure", { name });
    setTimeout(() => {
      button.classList.remove("armed");
      button.textContent = t("saved.remove");
    }, 4000);
  }
}
