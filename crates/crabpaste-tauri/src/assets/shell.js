(() => {
  const navItems = [
    { id: "dashboard", href: "crabpaste_ui_dashboard.html", glyph: "dashboard", label: "Dashboard" },
    { id: "devices", href: "crabpaste_ui_device.html", glyph: "devices", label: "Devices" },
    { id: "layout", href: "crabpaste_ui_streams.html", glyph: "layout", label: "Screen Layout" },
    { id: "settings", href: "crabpaste_ui_setting.html", glyph: "sharing", label: "Sharing" },
    { id: "security", href: "crabpaste_ui_security.html", glyph: "security", label: "Security" }
  ];

  const invoke = window.__TAURI__?.core?.invoke ?? (async () => {
    throw new Error("Tauri API is unavailable.");
  });

  function $(id) {
    return document.getElementById(id);
  }

  function escapeHtml(value) {
    return String(value ?? "").replace(/[&<>"']/g, (char) => ({
      "&": "&amp;",
      "<": "&lt;",
      ">": "&gt;",
      "\"": "&quot;",
      "'": "&#39;"
    })[char]);
  }

  function shareSettings(raw) {
    const settings = raw ?? {};
    return {
      shareClipboard: settings.share_clipboard ?? settings.shareClipboard ?? true,
      shareKeyboard: settings.share_keyboard ?? settings.shareKeyboard ?? false,
      shareMouse: settings.share_mouse ?? settings.shareMouse ?? false,
      pauseAll: settings.pause_all ?? settings.pauseAll ?? false
    };
  }

  function controlLabel(controlStatus) {
    const state = controlStatus?.state ?? { state: "local" };
    if (state.state === "remote") {
      return controlStatus?.active_client_name
        ? `Remote: ${controlStatus.active_client_name}`
        : "Remote";
    }
    return "Local";
  }

  function statusPill(label, tone = "info") {
    return `<span class="pill ${tone}">${escapeHtml(label)}</span>`;
  }

  function channelPill(label, enabled) {
    return `<span class="channel ${enabled ? "on" : ""}">${escapeHtml(label)} ${enabled ? "On" : "Off"}</span>`;
  }

  function renderHeader() {
    return `
      <header class="titlebar">
        <div class="brand">
          <span class="brand-mark" aria-hidden="true"></span>
          <span>
            <span class="brand-name">Crabpaste</span>
            <span class="brand-subtitle">LAN input sharing</span>
          </span>
        </div>
        <div class="titlebar-actions">
          <span id="shell-control-status" class="pill info">Local</span>
        </div>
      </header>`;
  }

  function renderSidebar(activePage, footer) {
    const links = navItems.map((item) => {
      const active = item.id === activePage ? " active" : "";
      return `
        <a class="nav-link${active}" href="${item.href}" title="${item.label}">
          <span class="nav-glyph ${item.glyph}" aria-hidden="true"></span>
          <span class="nav-label">${item.label}</span>
        </a>`;
    }).join("");

    const footerHtml = footer === "pair"
      ? `<button data-shell-action="pair" class="button primary" style="width:100%;">Pair device</button>`
      : `<div class="pill good" style="width:100%; justify-content:center;">Running</div>`;

    return `
      <aside class="sidebar">
        <div class="device-identity">
          <p class="eyebrow">This device</p>
          <p class="identity-name" data-sidebar-device-name>Loading...</p>
          <p class="identity-meta" id="sidebar-bind">-</p>
        </div>
        <nav class="nav">${links}</nav>
        <div class="sidebar-footer">${footerHtml}</div>
      </aside>`;
  }

  async function loadShellStatus() {
    try {
      const info = await invoke("get_info");
      const control = $("shell-control-status");
      const statusLabel = controlLabel(info.control_status);
      if (control) {
        control.textContent = statusLabel;
        control.className = `pill ${statusLabel === "Local" ? "info" : "warn"}`;
      }

      document.querySelectorAll("[data-sidebar-device-name]").forEach((node) => {
        node.textContent = info.device.device_name;
      });

      const bind = $("sidebar-bind");
      if (bind) bind.textContent = info.bind_addr;
    } catch (error) {
      console.error(error);
    }
  }

  function bindShellActions() {
    document.addEventListener("click", (event) => {
      const pairButton = event.target.closest("[data-shell-action='pair']");
      if (pairButton) {
        document.dispatchEvent(new CustomEvent("crabpaste:open-pair-modal"));
      }
    });
  }

  function setToggle(id, enabled) {
    const toggle = $(id);
    if (!toggle) return;
    toggle.classList.toggle("on", Boolean(enabled));
    toggle.setAttribute("aria-pressed", String(Boolean(enabled)));
  }

  function renderToggle(id, enabled) {
    return `
      <button id="${id}" class="toggle ${enabled ? "on" : ""}" aria-pressed="${enabled ? "true" : "false"}">
        <span class="toggle-knob"></span>
      </button>`;
  }

  function initShell({ activePage, footer = "running" }) {
    const shell = $("app-shell");
    const main = document.querySelector("[data-app-main]");
    shell.innerHTML = renderHeader();
    main.insertAdjacentHTML("afterbegin", renderSidebar(activePage, footer));
    bindShellActions();
    loadShellStatus();
    setInterval(loadShellStatus, 3000);
  }

  window.CrabpasteUI = {
    $,
    channelPill,
    controlLabel,
    escapeHtml,
    initShell,
    invoke,
    loadShellStatus,
    renderToggle,
    setToggle,
    shareSettings,
    statusPill
  };
})();
