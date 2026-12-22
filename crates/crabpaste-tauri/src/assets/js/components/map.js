import { invoke } from "../api.js";
import { t } from "../i18n.js";
import { refresh } from "../store.js";
import { attempt, escapeHtml, h, icons, setHtml } from "../utils.js";

const PADDING_PX = 36;
/** Free space around the displays to drop a device into, as a share of their size. */
const DROP_MARGIN = 0.28;
const DRAG_START_PX = 4;
const HUES = 4;

/**
 * The displays of this machine with the other machines around them, in the
 * same proportions as on the desk. Machines are dragged where they stand.
 */
export function createMap(root, { onSelect }) {
  root.innerHTML = `<div class="map-field"></div><div class="map-tray"></div>`;
  const field = root.querySelector(".map-field");
  const tray = root.querySelector(".map-tray");
  let snapshot = null;
  let view = { scale: 0.1, x: 0, y: 0 };
  let selected = null;
  let drag = null;

  const resizeObserver = new ResizeObserver(() => snapshot && !drag && draw());
  resizeObserver.observe(field);

  function draw() {
    const placed = snapshot.peers.filter((peer) => peer.placed);
    view = fit(field, [...snapshot.monitors, ...placed.flatMap(screensOf)]);
    const own = snapshot.monitors.map((monitor) => screenHtml(snapshot.device, monitor, monitor, {
      own: true,
      main: monitor.is_primary
    })).join("");
    setHtml(field, own + placed.map(machineHtml).join(""));

    const waiting = snapshot.peers.filter((peer) => !peer.placed);
    tray.hidden = waiting.length === 0;
    setHtml(tray, waiting.length === 0 ? "" : `<span>${h("map.waiting")}</span>` + waiting.map((peer) =>
      `<button class="chip" data-peer="${escapeHtml(peer.device_id)}">${escapeHtml(peer.device_name)}</button>`
    ).join(""));
  }

  function machineHtml(peer) {
    const box = boxOf(peer, peer.placed.placement);
    const main = peer.monitors.find((monitor) => monitor.is_primary) ?? peer.monitors[0];
    const screens = peer.monitors.map((monitor, index) => screenHtml(peer, monitor, screensOf(peer)[index], {
      main: monitor === main,
      origin: box
    })).join("");
    const label = `${peer.device_name}, ${t(peer.connected ? "device.connected" : "device.offline")}, ${t(`map.position.${peer.placed.position}`)}`;
    return `
      <div class="machine hue-${hueOf(peer)}${peer.connected ? "" : " offline"}${peer.device_id === selected ? " selected" : ""}"
        data-peer="${escapeHtml(peer.device_id)}" tabindex="0" role="button" aria-label="${escapeHtml(label)}"
        style="${styleOf(box)}">${screens}</div>`;
  }

  function screenHtml(device, monitor, rect, { own = false, main = false, origin = null }) {
    const id = device.device_id;
    const hasMouse = snapshot.mouse_at === id;
    const hasKeyboard = snapshot.keyboard_at === id;
    const marks = main && (hasMouse || hasKeyboard)
      ? `<span class="marks">${hasMouse ? icons.cursor : ""}${hasKeyboard ? icons.keyboard : ""}</span>`
      : "";
    const text = main
      ? `<b class="truncate">${escapeHtml(own ? t("map.thisPc") : device.device_name)}</b>`
      : "";
    return `
      <div class="screen${own ? " own" : ""}${hasMouse ? " active" : ""}" style="${styleOf(rect, origin)}">
        <div class="screen-text">${text}<small>${monitor.width} × ${monitor.height}</small>${marks}</div>
      </div>`;
  }

  function hueOf(peer) {
    const ids = snapshot.peers.map((peer) => peer.device_id).sort();
    return ids.indexOf(peer.device_id) % HUES;
  }

  function styleOf(rect, origin = null) {
    const left = origin ? (rect.x - origin.x) * view.scale : (rect.x - view.x) * view.scale + view.left;
    const top = origin ? (rect.y - origin.y) * view.scale : (rect.y - view.y) * view.scale + view.top;
    return `left:${left.toFixed(1)}px;top:${top.toFixed(1)}px;` +
      `width:${(rect.width * view.scale).toFixed(1)}px;height:${(rect.height * view.scale).toFixed(1)}px`;
  }

  // ---- dragging ----------------------------------------------------------

  root.addEventListener("pointerdown", (event) => {
    const handle = event.target.closest("[data-peer]");
    if (event.button !== 0) return;
    if (!handle) {
      select(null);
      return;
    }
    const peer = snapshot.peers.find((peer) => peer.device_id === handle.dataset.peer);
    if (!peer) return;
    const placement = peer.placed?.placement ?? { x: 0, y: 0, scale: scaleFor(peer) };
    drag = { peer, placement, startX: event.clientX, startY: event.clientY, moved: false, target: null };
    if (!peer.placed) {
      // Picked up from the tray: hangs centered on the pointer.
      const box = boxOf(peer, placement);
      const at = toDesktop(event);
      drag.placement = { ...placement, x: at.x - box.width / 2, y: at.y - box.height / 2 };
    }
    root.setPointerCapture(event.pointerId);
    event.preventDefault();
    if (peer.placed) {
      select(peer.device_id);
      field.querySelector(`[data-peer="${CSS.escape(peer.device_id)}"]`)?.focus({ preventScroll: true });
    }
  });

  root.addEventListener("pointermove", (event) => {
    if (!drag) return;
    const dx = event.clientX - drag.startX;
    const dy = event.clientY - drag.startY;
    if (!drag.moved) {
      if (Math.hypot(dx, dy) < DRAG_START_PX) return;
      drag.moved = true;
      startGhost();
    }
    drag.target = {
      x: Math.round(drag.placement.x + dx / view.scale),
      y: Math.round(drag.placement.y + dy / view.scale)
    };
    drag.floating.style.cssText = styleOf(boxOf(drag.peer, { ...drag.placement, ...drag.target }));
    previewSpot();
  });

  root.addEventListener("pointerup", () => finishDrag(true));
  root.addEventListener("pointercancel", () => finishDrag(false));

  function startGhost() {
    drag.floating = document.createElement("div");
    drag.floating.className = `floating hue-${hueOf(drag.peer)}`;
    drag.ghost = document.createElement("div");
    drag.ghost.className = `ghost hue-${hueOf(drag.peer)}`;
    drag.ghost.hidden = true;
    field.append(drag.ghost, drag.floating);
    field.querySelector(`.machine[data-peer="${CSS.escape(drag.peer.device_id)}"]`)?.classList.add("lifted");
  }

  /** Shows where the device would snap to; one question at a time. */
  async function previewSpot() {
    const mine = drag;
    if (mine.asking) {
      mine.askAgain = true;
      return;
    }
    mine.asking = true;
    try {
      const spot = await invoke("preview_placement", { deviceId: mine.peer.device_id, ...mine.target, align: true });
      if (drag === mine) {
        mine.ghost.hidden = false;
        mine.ghost.style.cssText = styleOf(boxOf(mine.peer, spot.placement));
      }
    } catch {
      // The drop itself reports what is wrong.
    }
    mine.asking = false;
    if (mine.askAgain && drag === mine) {
      mine.askAgain = false;
      previewSpot();
    }
  }

  async function finishDrag(commit) {
    if (!drag) return;
    const { peer, moved, target, floating, ghost } = drag;
    if (moved && commit) {
      await place(peer, target, true);
    } else if (!moved && commit && !peer.placed) {
      await place(peer, besideEverything(peer), true);
    }
    floating?.remove();
    ghost?.remove();
    drag = null;
    draw();
  }

  async function place(peer, target, align) {
    await attempt(async () => {
      await invoke("place_device", {
        deviceId: peer.device_id,
        x: Math.round(target.x),
        y: Math.round(target.y),
        align
      });
      selected = peer.device_id;
      const next = await invoke("get_snapshot");
      snapshot = next;
      refresh();
    });
    onSelect();
  }

  function besideEverything(peer) {
    const all = boundsOf([...snapshot.monitors, ...snapshot.peers.filter((peer) => peer.placed).flatMap(screensOf)]);
    const box = boxOf(peer, { x: 0, y: 0, scale: scaleFor(peer) });
    return { x: all.x + all.width, y: all.y + (all.height - box.height) / 2 };
  }

  /** The same apparent size, whatever display scaling either side uses. */
  function scaleFor(peer) {
    const main = (monitors) => (monitors.find((monitor) => monitor.is_primary) ?? monitors[0])?.scale ?? 1;
    return main(snapshot.monitors) / main(peer.monitors);
  }

  function toDesktop(event) {
    const area = field.getBoundingClientRect();
    return {
      x: (event.clientX - area.left - view.left) / view.scale + view.x,
      y: (event.clientY - area.top - view.top) / view.scale + view.y
    };
  }

  // ---- keyboard ----------------------------------------------------------

  root.addEventListener("keydown", (event) => {
    const peerId = event.target.closest(".machine")?.dataset.peer;
    const peer = snapshot?.peers.find((peer) => peer.device_id === peerId);
    if (!peer?.placed) {
      const chip = event.target.closest(".chip");
      if (chip && (event.key === "Enter" || event.key === " ")) {
        event.preventDefault();
        const waiting = snapshot.peers.find((peer) => peer.device_id === chip.dataset.peer);
        place(waiting, besideEverything(waiting), true).then(draw);
      }
      return;
    }
    const step = event.shiftKey ? 1 : 10;
    const moves = { ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, -step], ArrowDown: [0, step] };
    if (moves[event.key]) {
      event.preventDefault();
      const [dx, dy] = moves[event.key];
      const { x, y } = peer.placed.placement;
      place(peer, { x: x + dx, y: y + dy }, false).then(() => {
        draw();
        field.querySelector(`[data-peer="${CSS.escape(peerId)}"]`)?.focus();
      });
    } else if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      select(peerId);
    } else if (event.key === "Delete") {
      attempt(() => invoke("unplace_device", { deviceId: peerId }).then(refresh));
    }
  });

  function select(peerId) {
    if (selected === peerId) return;
    selected = peerId;
    for (const machine of field.querySelectorAll(".machine")) {
      machine.classList.toggle("selected", machine.dataset.peer === peerId);
    }
    onSelect();
  }

  /** The display of ours a placed device touches, and its offset along that edge. */
  function anchorOf(peer) {
    const box = boxOf(peer, peer.placed.placement);
    const { position } = peer.placed;
    const sideways = position === "left" || position === "right";
    const touching = snapshot.monitors.filter((monitor) => {
      const gap = {
        left: box.x + box.width - monitor.x,
        right: box.x - (monitor.x + monitor.width),
        top: box.y + box.height - monitor.y,
        bottom: box.y - (monitor.y + monitor.height)
      }[position];
      return Math.abs(gap) <= 2 && (sideways
        ? box.y < monitor.y + monitor.height && monitor.y < box.y + box.height
        : box.x < monitor.x + monitor.width && monitor.x < box.x + box.width);
    });
    const anchor = touching[0] ?? null;
    return { anchor, box, sideways, along: anchor ? (sideways ? box.y - anchor.y : box.x - anchor.x) : 0 };
  }

  return {
    render(next) {
      snapshot = next;
      if (selected && !next.peers.some((peer) => peer.device_id === selected && peer.placed)) selected = null;
      if (!selected) selected = next.peers.find((peer) => peer.placed)?.device_id ?? null;
      if (!drag) draw();
    },
    selected: () => selected,
    anchorOf,
    async align(peerId, edge) {
      const peer = snapshot.peers.find((peer) => peer.device_id === peerId);
      const { anchor, box, sideways } = anchorOf(peer);
      if (!anchor) return;
      const [start, size, own] = sideways
        ? [anchor.y, anchor.height, box.height]
        : [anchor.x, anchor.width, box.width];
      const offset = { top: 0, left: 0, middle: (size - own) / 2, center: (size - own) / 2, bottom: size - own, right: size - own }[edge];
      const { x, y } = peer.placed.placement;
      await place(peer, sideways ? { x, y: start + offset } : { x: start + offset, y }, false);
    }
  };
}

function boundsOf(rects) {
  const left = Math.min(...rects.map((rect) => rect.x));
  const top = Math.min(...rects.map((rect) => rect.y));
  const right = Math.max(...rects.map((rect) => rect.x + rect.width));
  const bottom = Math.max(...rects.map((rect) => rect.y + rect.height));
  return { x: left, y: top, width: right - left, height: bottom - top };
}

/** Outline of a whole machine in our desktop pixels. */
function boxOf(peer, placement) {
  const all = boundsOf(peer.monitors);
  return { x: placement.x, y: placement.y, width: all.width * placement.scale, height: all.height * placement.scale };
}

/** Each display of a placed machine in our desktop pixels. */
function screensOf(peer) {
  const all = boundsOf(peer.monitors);
  const { x, y, scale } = peer.placed.placement;
  return peer.monitors.map((monitor) => ({
    x: x + (monitor.x - all.x) * scale,
    y: y + (monitor.y - all.y) * scale,
    width: monitor.width * scale,
    height: monitor.height * scale
  }));
}

function fit(field, rects) {
  if (rects.length === 0) return { scale: 0.1, x: 0, y: 0, left: 0, top: 0 };
  const all = boundsOf(rects);
  const width = Math.max(1, field.clientWidth - PADDING_PX * 2);
  const height = Math.max(1, field.clientHeight - PADDING_PX * 2);
  const scale = Math.min(width / (all.width * (1 + DROP_MARGIN)), height / (all.height * (1 + DROP_MARGIN)));
  return {
    scale,
    x: all.x,
    y: all.y,
    left: (field.clientWidth - all.width * scale) / 2,
    top: (field.clientHeight - all.height * scale) / 2
  };
}
