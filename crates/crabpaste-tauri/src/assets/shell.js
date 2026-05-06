(() => {
  const navItems = [
    { id: "devices", href: "crabpaste_ui_device.html", icon: "devices", label: "Devices" },
    { id: "streams", href: "crabpaste_ui_streams.html", icon: "dynamic_feed", label: "Streams" },
    { id: "security", href: "crabpaste_ui_security.html", icon: "verified_user", label: "Security" },
    { id: "settings", href: "crabpaste_ui_setting.html", icon: "settings", label: "Settings" }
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

  function renderHeader(showPeerCount) {
    const peerStatus = showPeerCount ? `
      <div id="sync-status" class="hidden sm:flex items-center gap-3 rounded-xl border border-white/10 bg-surface-container-low px-4 py-2 mr-2">
        <div class="h-6 w-px bg-gradient-to-b from-primary to-transparent"></div>
        <div class="flex flex-col">
          <span class="text-[10px] font-label text-slate-400 uppercase tracking-widest">Connected Peers</span>
          <span class="text-xs font-bold text-tertiary" id="peer-count">0</span>
        </div>
      </div>` : "";

    return `
      <header class="flex justify-between items-center px-6 h-14 w-full fixed top-0 z-50 bg-[#041329]/80 backdrop-blur-xl inner-glow-outline-variant-20">
        <div class="flex items-center gap-3">
          <div class="w-8 h-8 rounded-lg primary-gradient flex items-center justify-center shadow-lg shadow-primary-container/20">
            <span class="material-symbols-outlined text-on-primary-container text-xl" style="font-variation-settings: 'FILL' 1;">content_paste</span>
          </div>
          <h1 class="text-xl font-bold tracking-wider text-[#00B4FF] uppercase font-headline">Crabpaste</h1>
        </div>
        <div class="flex items-center gap-2">
          ${peerStatus}
          <button data-window-action="minimize" class="p-2 text-slate-400 hover:text-white hover:bg-white/5 transition-colors rounded-lg">
            <span class="material-symbols-outlined text-[18px]">minimize</span>
          </button>
          <button data-window-action="close" class="p-2 text-slate-400 hover:text-red-400 hover:bg-red-500/10 transition-colors rounded-lg">
            <span class="material-symbols-outlined text-[18px]">close</span>
          </button>
        </div>
      </header>`;
  }

  function renderNavItem(item, activePage) {
    const isActive = item.id === activePage;
    const classes = isActive
      ? "flex items-center gap-3 px-4 py-3 rounded-xl bg-gradient-to-r from-[#00B4FF]/20 to-transparent border-l-2 border-[#00B4FF] text-[#00B4FF] font-label uppercase text-xs tracking-widest"
      : "flex items-center gap-3 px-4 py-3 rounded-xl text-slate-500 hover:text-slate-300 hover:bg-white/5 font-label uppercase text-xs tracking-widest";
    const fill = isActive ? " style=\"font-variation-settings: 'FILL' 1;\"" : "";

    return `
      <a class="${classes}" href="${item.href}">
        <span class="material-symbols-outlined"${fill}>${item.icon}</span>
        <span>${item.label}</span>
      </a>`;
  }

  function renderFooter(kind) {
    if (kind === "pair") {
      return `
        <button data-shell-action="pair" class="mt-auto mx-2 py-3 primary-gradient rounded-xl font-label text-xs font-bold uppercase tracking-widest text-on-primary-container shadow-lg shadow-primary-container/20 active:scale-95 transition-transform">
          Pair New Device
        </button>`;
    }

    if (kind === "running") {
      return `
        <div class="mt-auto mx-2 rounded-xl border border-tertiary/20 bg-tertiary/5 px-4 py-3">
          <div class="flex items-center gap-2">
            <div class="h-2 w-2 rounded-full bg-tertiary animate-pulse"></div>
            <span class="font-label text-[10px] uppercase tracking-widest text-tertiary">Running</span>
          </div>
        </div>`;
    }

    return "";
  }

  function renderSidebar(activePage, footer) {
    return `
      <aside class="fixed left-0 top-14 bottom-0 flex flex-col p-4 bg-[#041329] w-64 border-r border-white/5 hidden md:flex">
        <div class="mb-8 px-2">
          <div class="flex items-center gap-3 mb-1">
            <div class="w-8 h-8 rounded-full bg-surface-container-high flex items-center justify-center">
              <span class="material-symbols-outlined text-primary text-sm">computer</span>
            </div>
            <div>
              <p class="text-on-surface font-headline font-bold text-sm" data-sidebar-device-name>Loading...</p>
              <p class="text-[10px] text-tertiary font-label tracking-widest uppercase">This Device</p>
            </div>
          </div>
        </div>
        <nav class="flex-1 space-y-1">
          ${navItems.map((item) => renderNavItem(item, activePage)).join("")}
        </nav>
        ${renderFooter(footer)}
      </aside>`;
  }

  async function loadSidebarDeviceName() {
    try {
      const info = await invoke("get_info");
      document.querySelectorAll("[data-sidebar-device-name]").forEach((node) => {
        node.textContent = info.device.device_name;
      });
    } catch (error) {
      console.error(error);
    }
  }

  async function loadPeerCount() {
    const count = $("peer-count");
    if (!count) return;

    try {
      const peers = await invoke("get_peers");
      count.textContent = peers.length;
    } catch (error) {
      console.error(error);
    }
  }

  function bindShellActions() {
    document.addEventListener("click", (event) => {
      const windowButton = event.target.closest("[data-window-action]");
      if (windowButton) {
        const currentWindow = window.__TAURI__?.window?.getCurrent();
        if (windowButton.dataset.windowAction === "minimize") currentWindow?.minimize();
        if (windowButton.dataset.windowAction === "close") currentWindow?.close();
        return;
      }

      const shellButton = event.target.closest("[data-shell-action='pair']");
      if (shellButton) {
        document.dispatchEvent(new CustomEvent("crabpaste:open-pair-modal"));
      }
    });
  }

  function initShell({ activePage, footer, showPeerCount = false }) {
    $("app-shell").innerHTML = renderHeader(showPeerCount);
    document.querySelector("[data-app-main]").insertAdjacentHTML("afterbegin", renderSidebar(activePage, footer));
    bindShellActions();
    loadSidebarDeviceName();

    if (showPeerCount) {
      loadPeerCount();
      setInterval(loadPeerCount, 3000);
    }
  }

  window.CrabpasteUI = {
    $,
    escapeHtml,
    initShell,
    invoke,
    loadSidebarDeviceName
  };
})();
