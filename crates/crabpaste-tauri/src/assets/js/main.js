import { setControlTarget, syncPairingCodeDisplay } from "./components/ui.js";
import { applyLanguage, t } from "./i18n.js";
import * as dashboardPage from "./pages/dashboard.js";
import * as devicesPage from "./pages/devices.js";
import * as layoutPage from "./pages/layout.js";
import * as pairingPage from "./pages/pairing.js";
import * as settingsPage from "./pages/settings.js";
import { getSnapshot, refreshNow, setActiveRoute, startPolling, subscribe } from "./store.js";
import { $, controlLabel, escapeHtml, isRemoteControl } from "./utils.js";

const THEME_KEY = "crabpaste.theme";

const routes = {
  dashboard: { titleKey: "nav.dashboard", module: dashboardPage },
  pairing: { titleKey: "nav.pairing", module: pairingPage },
  devices: { titleKey: "nav.devices", module: devicesPage },
  layout: { titleKey: "nav.layout", module: layoutPage },
  settings: { titleKey: "nav.sharing", module: settingsPage }
};

const navItems = [
  { id: "dashboard", href: "#dashboard", glyph: "dashboard", labelKey: "nav.dashboard" },
  { id: "pairing", href: "#pairing", glyph: "pairing", labelKey: "nav.pairing" },
  { id: "devices", href: "#devices", glyph: "devices", labelKey: "nav.devices" },
  { id: "layout", href: "#layout", glyph: "layout", labelKey: "nav.layout" },
  { id: "settings", href: "#settings", glyph: "sharing", labelKey: "nav.sharing" }
];

let activeModule = null;

function readTheme() {
  try {
    return localStorage.getItem(THEME_KEY) === "dark" ? "dark" : "light";
  } catch {
    return "light";
  }
}

function applyTheme(theme) {
  const next = theme === "dark" ? "dark" : "light";
  document.documentElement.dataset.theme = next;
  try {
    localStorage.setItem(THEME_KEY, next);
  } catch {
    // Ignore storage quota/privacy-mode errors.
  }
  const label = $("theme-label");
  const button = $("theme-toggle");
  if (label) label.textContent = next === "dark" ? t("theme.dark") : t("theme.light");
  if (button) {
    button.setAttribute("aria-label", next === "dark" ? t("theme.switchLight") : t("theme.switchDark"));
  }
}

function renderShell() {
  const links = navItems.map((item) => {
    const label = t(item.labelKey);
    return `
      <a class="nav-link" data-nav="${item.id}" href="${item.href}" title="${escapeHtml(label)}" data-i18n-title="${item.labelKey}">
        <span class="nav-glyph ${item.glyph}" aria-hidden="true"></span>
        <span class="nav-label" data-i18n="${item.labelKey}">${escapeHtml(label)}</span>
      </a>`;
  }).join("");

  $("app-shell").innerHTML = `
    <header class="titlebar">
      <div class="brand">
        <img class="brand-mark" src="assets/app-icon.png" alt="" aria-hidden="true"/>
        <span>
          <span class="brand-name">Crabpaste</span>
          <span class="brand-subtitle" data-i18n="app.subtitle">${t("app.subtitle")}</span>
        </span>
      </div>
      <div class="titlebar-actions">
        <button id="theme-toggle" class="button ghost theme-button" type="button" aria-label="${t("theme.switchDark")}">
          <span class="theme-icon" aria-hidden="true"></span>
          <span id="theme-label">${t("theme.light")}</span>
        </button>
        <span id="shell-control-status" class="pill info">${t("common.local")}</span>
      </div>
    </header>`;

  $("app-sidebar").innerHTML = `
    <div class="device-identity">
      <p class="eyebrow" data-i18n="thisDevice">${t("thisDevice")}</p>
      <p class="identity-name truncate" id="sidebar-device-name">${t("common.loading")}</p>
      <p class="identity-meta truncate" id="sidebar-bind">-</p>
    </div>
    <nav class="nav">${links}</nav>
    <div class="sidebar-footer">
      <div id="sidebar-agent-pill" class="pill good" style="width:100%; justify-content:center;" data-i18n="common.running">${t("common.running")}</div>
    </div>`;
}

function renderHealthBanner(health) {
  const banner = $("health-banner");
  const pill = $("sidebar-agent-pill");
  if (!banner || !health) return;

  if (!health.agentOk) {
    banner.className = "alert danger visible";
    banner.innerHTML = `<strong>${escapeHtml(t("dashboard.healthAgentDown"))}</strong>${escapeHtml(t("dashboard.healthAgentDownHelp", { error: health.startupError ?? "" }))}`;
    if (pill) {
      // The full message is in the banner; the 196px sidebar gets a short one.
      pill.className = "pill danger";
      pill.dataset.i18n = "common.stopped";
      pill.textContent = t("common.stopped");
    }
    return;
  }

  if (pill) {
    pill.className = "pill good";
    pill.dataset.i18n = "common.running";
    pill.textContent = t("common.running");
  }
  if (!health.discoveryActive) {
    banner.className = "alert warn visible";
    banner.innerHTML = `<strong>${escapeHtml(t("dashboard.healthDiscoveryOff"))}</strong>${escapeHtml(t("dashboard.healthDiscoveryOffHelp", { port: health.listenPort }))}`;
    return;
  }
  banner.className = "alert";
  banner.innerHTML = "";
}

function updateShellStatus(snapshot) {
  renderHealthBanner(snapshot.health);
  if (!snapshot.info) return;
  const info = snapshot.info;
  const control = $("shell-control-status");
  if (control) {
    control.textContent = controlLabel(info.control_status);
    control.className = `pill ${isRemoteControl(info.control_status) ? "warn" : "info"}`;
  }
  const name = $("sidebar-device-name");
  if (name) name.textContent = info.device.device_name;
  const bind = $("sidebar-bind");
  if (bind) bind.textContent = info.bind_addr;
}

function parseHash() {
  const raw = window.location.hash.replace(/^#/, "");
  const [name, query = ""] = raw.split("?");
  const id = routes[name] ? name : "dashboard";
  return { id, params: new URLSearchParams(query) };
}

function navigateFromHash() {
  const { id, params } = parseHash();
  const route = routes[id];
  const viewRoot = $("view-root");
  if (!viewRoot) return;

  if (activeModule?.unmount) {
    activeModule.unmount(viewRoot);
  }
  setActiveRoute(id);
  // Fetch the new page's data now instead of on the next 3s tick.
  refreshNow();
  activeModule = route.module;
  document.title = `Crabpaste | ${t(route.titleKey)}`;

  document.querySelectorAll("[data-nav]").forEach((link) => {
    link.classList.toggle("active", link.dataset.nav === id);
  });

  route.module.mount(viewRoot, { params });
  applyLanguage(viewRoot);
  syncPairingCodeDisplay();
  route.module.render(getSnapshot());
  $("content-scroll")?.scrollTo({ top: 0 });
}

function init() {
  renderShell();
  applyLanguage(document);
  applyTheme(readTheme());

  $("theme-toggle")?.addEventListener("click", () => {
    applyTheme(readTheme() === "dark" ? "light" : "dark");
  });

  document.addEventListener("crabpaste:language-changed", () => {
    applyTheme(readTheme());
    const { id } = parseHash();
    document.title = `Crabpaste | ${t(routes[id].titleKey)}`;
    const snapshot = getSnapshot();
    updateShellStatus(snapshot);
    activeModule?.render(snapshot);
    syncPairingCodeDisplay();
  });

  document.addEventListener("click", (event) => {
    const controlButton = event.target.closest("[data-control-target]");
    if (controlButton) {
      setControlTarget(controlButton.dataset.controlTarget);
      return;
    }

    const pairAddress = event.target.closest("[data-pair-address]");
    if (pairAddress) {
      window.location.hash = `#pairing?target=${encodeURIComponent(pairAddress.dataset.pairAddress)}`;
    }
  });

  subscribe((snapshot) => {
    updateShellStatus(snapshot);
    activeModule?.render(snapshot);
  });

  window.addEventListener("hashchange", navigateFromHash);
  navigateFromHash();
  startPolling();
}

init();
