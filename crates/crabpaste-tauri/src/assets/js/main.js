import { invoke } from "./api.js";
import { language, t } from "./i18n.js";
import * as devices from "./pages/devices.js";
import * as home from "./pages/home.js";
import * as settings from "./pages/settings.js";
import { getState, refresh, start, subscribe } from "./store.js";
import { $, attempt, escapeHtml, h, setHtml } from "./utils.js";

const pages = { home, devices, settings };
let current = null;

function pageFromHash() {
  const id = location.hash.slice(1);
  return pages[id] ? id : "home";
}

function show(id) {
  current = id;
  renderTabs();
  $("view").className = `view ${id}`;
  pages[id].mount($("view"));
  render(getState());
  $("view").scrollTo({ top: 0 });
}

function renderTabs() {
  setHtml($("tabs"), Object.keys(pages).map((id) =>
    `<a href="#${id}" ${id === current ? 'aria-current="page"' : ""}>${h(`tab.${id}`)}</a>`
  ).join(""));
}

function render(state) {
  renderNotices(state);
  const { snapshot } = state;
  $("pause-button").hidden = !snapshot;
  if (!snapshot) return;
  const paused = snapshot.share_settings.pause_all;
  $("own-name").textContent = snapshot.device.device_name;
  $("pause-button").textContent = t(paused ? "pause.resume" : "pause.pause");
  $("pause-button").classList.toggle("primary", paused);
  pages[current].render(snapshot);
}

function renderNotices({ health, snapshot, error }) {
  const notices = [];
  if (health && !health.agentOk) {
    notices.push(["error", h("notice.agentDown", { error: health.startupError })]);
  } else if (error) {
    notices.push(["error", h("error.other", { error })]);
  }
  if (snapshot) {
    if (health && !health.discoveryActive) notices.push(["info", h("notice.noDiscovery")]);
    if (snapshot.secure_desktop) notices.push(["info", h("notice.secureDesktop")]);
    else if (!snapshot.capture_running) notices.push(["error", h("notice.captureStopped")]);
    for (const peer of snapshot.peers.filter((peer) => peer.needs_pairing)) {
      notices.push(["info", h("notice.pairAgain", { name: peer.device_name })]);
    }
  }
  setHtml($("notices"), notices.map(([kind, html]) => `<p class="notice ${kind}">${html}</p>`).join(""));
}

/** Everything written in the chosen language outside the pages themselves. */
function applyLanguage() {
  document.documentElement.lang = language();
  invoke("set_tray_labels", {
    labels: {
      open: t("tray.open"),
      returnControl: t("tray.return"),
      pause: t("tray.pause"),
      quit: t("tray.quit"),
      controlling: t("tray.controlling"),
      paused: t("tray.paused")
    }
  }).catch(() => {});
}

$("pause-button").addEventListener("click", () => attempt(async () => {
  const paused = getState().snapshot.share_settings.pause_all;
  await invoke("update_preferences", { update: { pauseAll: !paused } });
  await refresh();
}));

document.addEventListener("crabpaste:language", () => {
  applyLanguage();
  show(current);
});
window.addEventListener("hashchange", () => show(pageFromHash()));
subscribe(render);
applyLanguage();
show(pageFromHash());
start();
