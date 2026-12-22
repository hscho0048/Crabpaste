import { invoke } from "../api.js";
import { createMap } from "../components/map.js";
import { t } from "../i18n.js";
import { refresh } from "../store.js";
import {
  $, attempt, channels, deviceName, escapeHtml, formatBytes, h, icons, setHtml, toggle, transferProblem
} from "../utils.js";

let map = null;
let latest = null;

export function mount(view) {
  view.innerHTML = `
    <section class="stage">
      <div id="status" class="status"></div>
      <div id="map" class="map"></div>
      <div id="inspector" class="inspector"></div>
    </section>
    <aside class="side">
      <section>
        <h2>${h("share.title")}</h2>
        <div id="channels" class="settings"></div>
      </section>
      <section class="transfers">
        <h2>${h("transfer.title")}</h2>
        <div id="transfers"></div>
      </section>
    </aside>`;
  map = createMap($("map"), { onSelect: () => latest && renderInspector(latest) });

  $("status").addEventListener("click", onAction);
  $("inspector").addEventListener("click", onAction);
  $("transfers").addEventListener("click", onAction);
  $("channels").addEventListener("change", saveChannels);
}

export function render(snapshot) {
  latest = snapshot;
  renderStatus(snapshot);
  map.render(snapshot);
  renderInspector(snapshot);
  renderChannels(snapshot);
  renderTransfers(snapshot);
}

function renderStatus(snapshot) {
  const { title, hint = "", actions = "" } = describe(snapshot);
  setHtml($("status"), `
    <div><h1>${escapeHtml(title)}</h1>${hint ? `<p>${escapeHtml(hint)}</p>` : ""}</div>
    <div class="actions">${actions}</div>`);
}

function describe(snapshot) {
  const here = snapshot.device.device_id;
  const comeBack = `<button class="button primary" data-act="return">${h("status.comeBack")}</button>`;
  const connect = `<a class="button primary" href="#devices">${h("status.connect")}</a>`;
  const connected = snapshot.peers.filter((peer) => peer.connected);

  if (snapshot.share_settings.pause_all) {
    return { title: t("status.paused") };
  }
  if (snapshot.drag) {
    const { items, label } = snapshot.drag;
    const what = items > 1 ? t("status.dragMany", { label, more: items - 1 }) : label;
    return { title: t("status.dragging", { what }), hint: t("status.draggingHint") };
  }
  if (snapshot.mouse_at !== here) {
    const name = deviceName(snapshot, snapshot.mouse_at);
    return { title: t("status.controlling", { name }), hint: t("status.controllingHint"), actions: comeBack };
  }
  if (snapshot.controlled_by) {
    const name = deviceName(snapshot, snapshot.controlled_by);
    return { title: t("status.controlled", { name }), actions: comeBack };
  }
  if (snapshot.keyboard_at !== here) {
    const name = deviceName(snapshot, snapshot.keyboard_at);
    return { title: t("status.keyboardAway", { name }), actions: comeBack };
  }
  if (snapshot.peers.length === 0) {
    return { title: t("status.noPeers"), hint: t("status.noPeersHint"), actions: connect };
  }
  if (connected.length === 0) {
    return { title: t("status.offline"), hint: t("status.offlineHint") };
  }
  if (!connected.some((peer) => peer.placed)) {
    return { title: t("status.unplaced") };
  }
  return { title: t("status.ready") };
}

function renderInspector(snapshot) {
  const peer = snapshot.peers.find((peer) => peer.device_id === map.selected());
  if (!peer?.placed) {
    setHtml($("inspector"), snapshot.peers.length > 0 ? `<p>${h("map.help")}</p>` : "");
    return;
  }
  const { position } = peer.placed;
  const sideways = position === "left" || position === "right";
  const align = (sideways ? ["top", "middle", "bottom"] : ["left", "center", "right"])
    .map((edge) => `<button class="button" data-act="align" data-edge="${edge}">${h(`map.align.${edge}`)}</button>`)
    .join("");
  setHtml($("inspector"), `
    <div class="inspector-name">
      <strong class="truncate">${escapeHtml(peer.device_name)}</strong>
      <span>${h(`map.position.${position}`)} ${escapeHtml(offsetText(snapshot, peer))}</span>
    </div>
    <div class="button-group" role="group" aria-label="${h("map.align")}">${align}</div>
    <button class="button" data-act="unplace">${h("map.unplace")}</button>
    <button class="button primary" data-act="control" ${peer.connected ? "" : "disabled"}>${h("map.control")}</button>`);
}

/** How far the device's edge is from the edge of the display it sits on. */
function offsetText(snapshot, peer) {
  const { anchor, along } = map.anchorOf(peer);
  if (!anchor) return "";
  const offset = Math.round(along);
  return offset === 0 ? t("map.aligned") : t("map.offset", { offset: offset > 0 ? `+${offset}` : offset });
}

function renderChannels(snapshot) {
  const on = channels(snapshot.share_settings);
  setHtml($("channels"),
    toggle("share-mouse", t("share.mouse"), on.mouse) +
    toggle("share-keyboard", t("share.keyboard"), on.keyboard) +
    toggle("share-clipboard", t("share.clipboard"), on.clipboard));
}

function saveChannels() {
  // Read before the refresh below draws the switches again.
  const update = {
    shareMouse: $("share-mouse").checked,
    shareKeyboard: $("share-keyboard").checked,
    shareClipboard: $("share-clipboard").checked,
    inputMode: "full"
  };
  attempt(async () => {
    await invoke("update_preferences", { update });
    await refresh();
  });
}

function renderTransfers(snapshot) {
  if (snapshot.transfers.length === 0) {
    setHtml($("transfers"), `<p class="empty">${h("transfer.empty")}</p>`);
    return;
  }
  setHtml($("transfers"), `<ul>${snapshot.transfers.map(transferRow).join("")}</ul>`);
}

function transferRow(transfer) {
  const incoming = transfer.direction === "incoming";
  const running = transfer.status === "started";
  const percent = transfer.total_bytes > 0
    ? Math.min(100, Math.floor((transfer.transferred_bytes / transfer.total_bytes) * 100))
    : 0;
  const name = transfer.items > 1
    ? t("status.dragMany", { label: transfer.label, more: transfer.items - 1 })
    : transfer.label;
  const facts = {
    started: transfer.total_bytes > 0
      ? `${formatBytes(transfer.transferred_bytes)} / ${formatBytes(transfer.total_bytes)}`
      : t("transfer.preparing"),
    completed: formatBytes(transfer.total_bytes),
    cancelled: t("transfer.cancelled"),
    failed: transferProblem(transfer.detail)
  }[transfer.status];
  const id = escapeHtml(transfer.id);
  const action = running
    ? `<button class="button small" data-act="cancel" data-id="${id}">${h("transfer.cancel")}</button>`
    : incoming && transfer.status === "completed"
      ? `<button class="button small" data-act="open" data-id="${id}">${h("transfer.open")}</button>`
      : "";
  return `
    <li class="transfer ${escapeHtml(transfer.status)}">
      ${incoming ? icons.down : icons.up}
      <div class="transfer-text">
        <span class="truncate" title="${escapeHtml(name)}">${escapeHtml(name)}</span>
        <small>${escapeHtml(transfer.peer_name)}, ${escapeHtml(facts)}</small>
        ${running ? `<progress max="100" value="${percent}" aria-label="${percent}%"></progress>` : ""}
      </div>
      ${action}
    </li>`;
}

function onAction(event) {
  const button = event.target.closest("[data-act]");
  if (!button) return;
  const peerId = map.selected();
  const actions = {
    return: () => invoke("return_control_to_local"),
    control: () => invoke("set_control_target", { deviceId: peerId }),
    unplace: () => invoke("unplace_device", { deviceId: peerId }),
    align: () => map.align(peerId, button.dataset.edge),
    cancel: () => invoke("cancel_transfer", { id: button.dataset.id }),
    open: () => invoke("open_transfer_folder", { id: button.dataset.id })
  };
  attempt(async () => {
    await actions[button.dataset.act]();
    await refresh();
  });
}
