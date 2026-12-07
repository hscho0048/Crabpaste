(() => {
  const themeStorageKey = "crabpaste.theme";
  const languageStorageKey = "crabpaste.language";

  const navItems = [
    { id: "dashboard", href: "crabpaste_ui_dashboard.html", glyph: "dashboard", labelKey: "nav.dashboard" },
    { id: "pairing", href: "crabpaste_ui_pairing.html", glyph: "pairing", labelKey: "nav.pairing" },
    { id: "devices", href: "crabpaste_ui_device.html", glyph: "devices", labelKey: "nav.devices" },
    { id: "layout", href: "crabpaste_ui_streams.html", glyph: "layout", labelKey: "nav.layout" },
    { id: "settings", href: "crabpaste_ui_setting.html", glyph: "sharing", labelKey: "nav.sharing" }
  ];

  const messages = {
    en: {
      "app.subtitle": "LAN input sharing",
      "common.apply": "Applying...",
      "common.applied": "Applied.",
      "common.available": "Available",
      "common.clipboard": "Clipboard",
      "common.clear": "Clear",
      "common.connected": "Connected",
      "common.control": "Control",
      "common.copy": "Copy",
      "common.copied": "Copied",
      "common.copyFailed": "Copy failed.",
      "common.failed": "Failed: {error}",
      "common.images": "Images",
      "common.input": "Input",
      "common.local": "Local",
      "common.loading": "Loading...",
      "common.new": "New",
      "common.nearby": "Nearby",
      "common.off": "Off",
      "common.offline": "Offline",
      "common.on": "On",
      "common.pair": "Pair",
      "common.paused": "Paused",
      "common.refresh": "Refresh",
      "common.remove": "Remove",
      "common.returnLocal": "Return local",
      "common.running": "Running",
      "common.save": "Save",
      "common.saved": "Saved",
      "common.saving": "Saving...",
      "common.secureDesktop": "Secure desktop",
      "control.remote": "Remote",
      "control.remoteNamed": "Remote: {name}",
      "dashboard.addressEyebrow": "This PC",
      "dashboard.captureLive": "Capture live",
      "dashboard.captureStopped": "Capture stopped",
      "dashboard.controlLabel": "Control",
      "dashboard.controlLocalNote": "Host input stays here",
      "dashboard.deviceMeta": "{name} - {address}",
      "dashboard.desktopReady": "Desktop ready",
      "dashboard.generateCode": "Generate code",
      "dashboard.inputBlocked": "Input blocked",
      "dashboard.noAvailable": "No available devices found.",
      "dashboard.openPairing": "Open pairing",
      "dashboard.pageTitle": "Dashboard",
      "dashboard.pairedLabel": "Paired",
      "dashboard.pairedNote": "Trusted devices",
      "dashboard.pairedNoteOne": "Trusted device",
      "dashboard.pairing": "Pairing",
      "dashboard.pairingHint": "Generate a code when pairing another PC.",
      "dashboard.recovery": "Recovery",
      "dashboard.recoveryEyebrow": "Input recovery",
      "dashboard.recoveryLocal": "Local control is available from this device.",
      "dashboard.recoveryRemote": "Remote control is active.",
      "dashboard.recovering": "Restoring local input control...",
      "dashboard.sharingLabel": "Sharing",
      "dashboard.sharingManage": "Manage sharing",
      "dashboard.sharingStatus": "Sharing status",
      "dashboard.sharingTitle": "Global sharing settings",
      "dashboard.tileNearbyNote": "mDNS discovery",
      "dashboard.tilePausedNote": "All channels stopped",
      "dashboard.pairCode": "Pairing code",
      "dashboard.healthAgentDown": "Background agent failed to start",
      "dashboard.healthAgentDownHelp": "Close any stale crabpaste-tauri.exe in Task Manager, make sure no other app holds the Crabpaste port, then restart. Details: {error}",
      "dashboard.healthDiscoveryOff": "LAN discovery (mDNS) is unavailable",
      "dashboard.healthDiscoveryOffHelp": "Devices will not appear automatically. Pair manually with the other PC's IP:port from the Pairing page. Listening on port {port}.",
      "dashboard.transfers": "File transfers",
      "dashboard.transfersEmpty": "Drag files from Explorer while controlling the other PC. Activity appears here.",
      "dashboard.connectionMap": "Device connections",
      "dashboard.diagnostics": "Diagnostics",
      "flow.thisPc": "This PC",
      "flow.target": "Control target",
      "flow.noTarget": "No active target",
      "flow.noTargetMeta": "Cross a screen edge to take control",
      "flow.controllingMeta": "Receiving your keyboard and mouse",
      "flow.captionLocal": "Input stays local",
      "flow.captionRemote": "Controlling",
      "transfer.incoming": "Received",
      "transfer.outgoing": "Sent",
      "transfer.started": "In progress",
      "transfer.completed": "Done",
      "transfer.failed": "Failed",
      "transfer.files": "{count} file(s)",
      "devices.availableDevices": "Available devices",
      "devices.failedAvailable": "Discovery failed.",
      "devices.failedSaved": "Failed to load saved devices.",
      "devices.noAvailable": "No available devices found.",
      "devices.noSaved": "No saved devices yet.",
      "devices.pageMeta": "Available devices first, saved pairings below.",
      "devices.pageTitle": "Devices",
      "devices.pairManually": "Pair manually",
      "devices.removeConfirm": "Remove this trusted device?",
      "devices.savedDevices": "Saved devices",
      "devices.savedPairingMeta": "Saved pairing - port {port} - {id}",
      "devices.sharingManaged": "Sharing controls are managed from the Sharing screen.",
      "input.full": "Full control",
      "input.keyboard_only": "Keyboard only",
      "input.mouse_only": "Mouse only",
      "input.off": "Input off",
      "layout.assignedSummary": "{name} at center - {count} available direction{plural} assigned.",
      "layout.autoPlace": "Auto place",
      "layout.canvas": "Canvas",
      "layout.clientPosition": "Client - {position}",
      "layout.device": "Device",
      "layout.devices": "Devices",
      "layout.dropPosition": "Drop {position}",
      "layout.failed": "Failed to load layout.",
      "layout.hostCenter": "Host - center",
      "layout.noAvailable": "No available layout devices.",
      "layout.noSelected": "No device selected.",
      "layout.pageTitle": "Screen layout",
      "layout.position.bottom": "bottom",
      "layout.position.center": "center",
      "layout.position.left": "left",
      "layout.position.right": "right",
      "layout.position.top": "top",
      "layout.saveLayout": "Save layout",
      "layout.saved": "Layout saved.",
      "layout.selected": "Selected",
      "layout.unplaced": "unplaced",
      "nav.dashboard": "Dashboard",
      "nav.devices": "Devices",
      "nav.layout": "Screen Layout",
      "nav.pairing": "Pairing",
      "nav.sharing": "Sharing",
      "pairing.addressEyebrow": "This PC address",
      "pairing.code": "Code",
      "pairing.codePlaceholder": "6 digits",
      "pairing.connect": "Connect",
      "pairing.devices": "Devices",
      "pairing.enterTargetAndCode": "Enter target and code.",
      "pairing.expired": "Expired",
      "pairing.generateCode": "Generate code",
      "pairing.generateFirst": "Generate a code before pairing.",
      "pairing.manualConnect": "Manual connect",
      "pairing.nearbyDevices": "Nearby devices",
      "pairing.noNearby": "No nearby devices found.",
      "pairing.pageTitle": "Pairing",
      "pairing.pairedWith": "Paired with {name}.",
      "pairing.pairing": "Pairing...",
      "pairing.receive": "Receive",
      "pairing.target": "Target",
      "pairing.targetPlaceholder": "IP:port or device name",
      "pairing.use": "Use",
      "settings.allowImagesCopy": "PNG clipboard images.",
      "settings.appInfo": "App info",
      "settings.appLanguage": "App language",
      "settings.behavior": "Behavior",
      "settings.bindAddress": "Listen address",
      "settings.channels": "Channels",
      "settings.clipboardCopy": "Text and image clipboard events.",
      "settings.device": "Device",
      "settings.deviceId": "Device ID",
      "settings.deviceName": "Device name",
      "settings.emptyDeviceName": "Device name cannot be empty.",
      "settings.images": "Clipboard images",
      "settings.languageCopy": "Controls the app UI language on this PC.",
      "settings.pageMeta": "Global sharing channels and local device identity.",
      "settings.pageTitle": "Sharing",
      "settings.pauseAll": "Pause all",
      "settings.pauseAllCopy": "Immediately stops sharing and releases remote control.",
      "settings.pollInterval": "Clipboard poll interval",
      "settings.pollInvalid": "Poll interval must be at least 100ms.",
      "settings.ready": "Ready",
      "settings.recovery": "Recovery",
      "settings.recoveryCopy": "Secure desktop interruptions return control to this PC.",
      "settings.saved": "Saved.",
      "settings.status": "Status",
      "theme.dark": "Dark",
      "theme.light": "Light",
      "theme.switchDark": "Switch to dark mode",
      "theme.switchLight": "Switch to light mode",
      "thisDevice": "This device"
    },
    ko: {
      "app.subtitle": "LAN 입력 공유",
      "common.apply": "적용 중...",
      "common.applied": "적용됨.",
      "common.available": "사용 가능",
      "common.clipboard": "클립보드",
      "common.clear": "지우기",
      "common.connected": "연결됨",
      "common.control": "제어",
      "common.copy": "복사",
      "common.copied": "복사됨",
      "common.copyFailed": "복사 실패.",
      "common.failed": "실패: {error}",
      "common.images": "이미지",
      "common.input": "입력",
      "common.local": "로컬",
      "common.loading": "불러오는 중...",
      "common.new": "새 기기",
      "common.nearby": "주변",
      "common.off": "꺼짐",
      "common.offline": "오프라인",
      "common.on": "켜짐",
      "common.pair": "페어링",
      "common.paused": "일시정지",
      "common.refresh": "새로고침",
      "common.remove": "삭제",
      "common.returnLocal": "로컬로 복귀",
      "common.running": "실행 중",
      "common.save": "저장",
      "common.saved": "저장됨",
      "common.saving": "저장 중...",
      "common.secureDesktop": "보안 데스크톱",
      "control.remote": "원격",
      "control.remoteNamed": "원격: {name}",
      "dashboard.addressEyebrow": "이 PC",
      "dashboard.captureLive": "캡처 실행 중",
      "dashboard.captureStopped": "캡처 중지됨",
      "dashboard.controlLabel": "제어",
      "dashboard.controlLocalNote": "입력 제어가 이 PC에 있음",
      "dashboard.deviceMeta": "{name} - {address}",
      "dashboard.desktopReady": "데스크톱 준비됨",
      "dashboard.generateCode": "코드 생성",
      "dashboard.inputBlocked": "입력 차단됨",
      "dashboard.noAvailable": "연결 가능한 기기가 없습니다.",
      "dashboard.openPairing": "페어링 열기",
      "dashboard.pageTitle": "대시보드",
      "dashboard.pairedLabel": "페어링",
      "dashboard.pairedNote": "저장된 기기",
      "dashboard.pairedNoteOne": "저장된 기기",
      "dashboard.pairing": "페어링",
      "dashboard.pairingHint": "다른 PC를 연결할 때 코드를 생성하세요.",
      "dashboard.recovery": "복구",
      "dashboard.recoveryEyebrow": "입력 복구",
      "dashboard.recoveryLocal": "이 PC에서 로컬 제어가 가능합니다.",
      "dashboard.recoveryRemote": "원격 제어가 활성화되었습니다.",
      "dashboard.recovering": "로컬 입력 제어를 복구하는 중...",
      "dashboard.sharingLabel": "공유",
      "dashboard.sharingManage": "공유 설정",
      "dashboard.sharingStatus": "공유 상태",
      "dashboard.sharingTitle": "전체 공유 설정",
      "dashboard.tileNearbyNote": "mDNS 발견",
      "dashboard.tilePausedNote": "모든 채널 중지됨",
      "dashboard.pairCode": "페어링 코드",
      "dashboard.healthAgentDown": "백그라운드 에이전트 시작 실패",
      "dashboard.healthAgentDownHelp": "작업 관리자에서 남아 있는 crabpaste-tauri.exe를 종료하고, 다른 앱이 Crabpaste 포트를 사용하고 있지 않은지 확인한 뒤 다시 시작하세요. 상세: {error}",
      "dashboard.healthDiscoveryOff": "LAN 검색(mDNS)을 사용할 수 없음",
      "dashboard.healthDiscoveryOffHelp": "기기가 자동으로 표시되지 않습니다. 페어링 화면에서 상대 PC의 IP:포트로 직접 페어링하세요. 수신 포트: {port}.",
      "dashboard.transfers": "파일 전송",
      "dashboard.transfersEmpty": "상대 PC를 제어하는 동안 탐색기에서 파일을 끌어다 놓으면 여기에 표시됩니다.",
      "dashboard.connectionMap": "기기 연결",
      "dashboard.diagnostics": "진단",
      "flow.thisPc": "이 PC",
      "flow.target": "제어 대상",
      "flow.noTarget": "활성 대상 없음",
      "flow.noTargetMeta": "화면 경계를 넘어가면 제어가 시작됩니다",
      "flow.controllingMeta": "이 PC의 키보드와 마우스를 받는 중",
      "flow.captionLocal": "입력이 로컬에 있음",
      "flow.captionRemote": "제어 중",
      "transfer.incoming": "받음",
      "transfer.outgoing": "보냄",
      "transfer.started": "진행 중",
      "transfer.completed": "완료",
      "transfer.failed": "실패",
      "transfer.files": "파일 {count}개",
      "devices.availableDevices": "연결 가능한 기기",
      "devices.failedAvailable": "기기 발견 실패.",
      "devices.failedSaved": "저장된 기기를 불러오지 못했습니다.",
      "devices.noAvailable": "연결 가능한 기기가 없습니다.",
      "devices.noSaved": "저장된 기기가 없습니다.",
      "devices.pageMeta": "연결 가능한 기기를 먼저 보여주고, 저장된 페어링은 아래에 표시합니다.",
      "devices.pageTitle": "기기",
      "devices.pairManually": "직접 페어링",
      "devices.removeConfirm": "이 신뢰된 기기를 삭제할까요?",
      "devices.savedDevices": "저장된 기기",
      "devices.savedPairingMeta": "저장된 페어링 - 포트 {port} - {id}",
      "devices.sharingManaged": "공유 제어는 공유 화면에서 관리됩니다.",
      "input.full": "전체 제어",
      "input.keyboard_only": "키보드만",
      "input.mouse_only": "마우스만",
      "input.off": "입력 꺼짐",
      "layout.assignedSummary": "{name} 중앙 - 사용 가능한 방향 {count}개 배치됨.",
      "layout.autoPlace": "자동 배치",
      "layout.canvas": "캔버스",
      "layout.clientPosition": "클라이언트 - {position}",
      "layout.device": "기기",
      "layout.devices": "기기",
      "layout.dropPosition": "{position}에 놓기",
      "layout.failed": "레이아웃을 불러오지 못했습니다.",
      "layout.hostCenter": "호스트 - 중앙",
      "layout.noAvailable": "배치 가능한 기기가 없습니다.",
      "layout.noSelected": "선택된 기기가 없습니다.",
      "layout.pageTitle": "화면 배치",
      "layout.position.bottom": "아래",
      "layout.position.center": "가운데",
      "layout.position.left": "왼쪽",
      "layout.position.right": "오른쪽",
      "layout.position.top": "위",
      "layout.saveLayout": "레이아웃 저장",
      "layout.saved": "레이아웃 저장됨.",
      "layout.selected": "선택됨",
      "layout.unplaced": "미배치",
      "nav.dashboard": "대시보드",
      "nav.devices": "기기",
      "nav.layout": "화면 배치",
      "nav.pairing": "페어링",
      "nav.sharing": "공유",
      "pairing.addressEyebrow": "이 PC 주소",
      "pairing.code": "코드",
      "pairing.codePlaceholder": "6자리",
      "pairing.connect": "연결",
      "pairing.devices": "기기",
      "pairing.enterTargetAndCode": "대상과 코드를 입력하세요.",
      "pairing.expired": "만료됨",
      "pairing.generateCode": "코드 생성",
      "pairing.generateFirst": "페어링 전에 코드를 생성하세요.",
      "pairing.manualConnect": "직접 연결",
      "pairing.nearbyDevices": "주변 기기",
      "pairing.noNearby": "주변 기기가 없습니다.",
      "pairing.pageTitle": "페어링",
      "pairing.pairedWith": "{name}와 페어링되었습니다.",
      "pairing.pairing": "페어링 중...",
      "pairing.receive": "받기",
      "pairing.target": "대상",
      "pairing.targetPlaceholder": "IP:포트 또는 기기 이름",
      "pairing.use": "사용",
      "settings.allowImagesCopy": "PNG 클립보드 이미지.",
      "settings.appInfo": "앱 정보",
      "settings.appLanguage": "앱 언어",
      "settings.behavior": "동작",
      "settings.bindAddress": "수신 주소",
      "settings.channels": "채널",
      "settings.clipboardCopy": "텍스트와 이미지 클립보드 이벤트.",
      "settings.device": "기기",
      "settings.deviceId": "기기 ID",
      "settings.deviceName": "기기 이름",
      "settings.emptyDeviceName": "기기 이름은 비워둘 수 없습니다.",
      "settings.images": "클립보드 이미지",
      "settings.languageCopy": "이 PC에서 앱 UI 언어를 바꿉니다.",
      "settings.pageMeta": "전체 공유 채널과 로컬 기기 정보를 관리합니다.",
      "settings.pageTitle": "공유",
      "settings.pauseAll": "전체 일시정지",
      "settings.pauseAllCopy": "공유를 즉시 멈추고 원격 제어를 해제합니다.",
      "settings.pollInterval": "클립보드 확인 간격",
      "settings.pollInvalid": "확인 간격은 최소 100ms 이상이어야 합니다.",
      "settings.ready": "준비됨",
      "settings.recovery": "복구",
      "settings.recoveryCopy": "보안 데스크톱 전환이 생기면 제어를 이 PC로 되돌립니다.",
      "settings.saved": "저장됨.",
      "settings.status": "상태",
      "theme.dark": "어두움",
      "theme.light": "밝음",
      "theme.switchDark": "어두운 모드로 전환",
      "theme.switchLight": "밝은 모드로 전환",
      "thisDevice": "이 기기"
    }
  };

  const invoke = window.__TAURI__?.core?.invoke ?? (async () => {
    throw new Error("Tauri API is unavailable.");
  });

  function $(id) {
    return document.getElementById(id);
  }

  function readTheme() {
    const saved = localStorage.getItem(themeStorageKey);
    return saved === "dark" ? "dark" : "light";
  }

  function readLanguage() {
    return localStorage.getItem(languageStorageKey) === "ko" ? "ko" : "en";
  }

  function t(key, values = {}) {
    const lang = readLanguage();
    const template = messages[lang]?.[key] ?? messages.en[key] ?? key;
    return template.replace(/\{(\w+)\}/g, (_, name) => String(values[name] ?? ""));
  }

  function applyTheme(theme) {
    const nextTheme = theme === "dark" ? "dark" : "light";
    document.documentElement.dataset.theme = nextTheme;
    localStorage.setItem(themeStorageKey, nextTheme);
    const label = $("theme-label");
    const button = $("theme-toggle");
    if (label) label.textContent = nextTheme === "dark" ? t("theme.dark") : t("theme.light");
    if (button) button.setAttribute("aria-label", nextTheme === "dark" ? t("theme.switchLight") : t("theme.switchDark"));
  }

  function applyLanguage() {
    document.documentElement.lang = readLanguage();
    document.querySelectorAll("[data-i18n]").forEach((node) => {
      node.textContent = t(node.dataset.i18n);
    });
    document.querySelectorAll("[data-i18n-placeholder]").forEach((node) => {
      node.setAttribute("placeholder", t(node.dataset.i18nPlaceholder));
    });
    document.querySelectorAll("[data-i18n-title]").forEach((node) => {
      node.setAttribute("title", t(node.dataset.i18nTitle));
    });
    applyTheme(readTheme());
  }

  function setLanguage(language) {
    localStorage.setItem(languageStorageKey, language === "ko" ? "ko" : "en");
    applyLanguage();
    document.dispatchEvent(new CustomEvent("crabpaste:language-changed"));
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
    const inputMode = settings.input_mode ?? settings.inputMode ?? "full";
    return {
      shareClipboard: settings.share_clipboard ?? settings.shareClipboard ?? true,
      shareKeyboard: settings.share_keyboard ?? settings.shareKeyboard ?? false,
      shareMouse: settings.share_mouse ?? settings.shareMouse ?? false,
      inputMode: normalizeInputMode(inputMode),
      pauseAll: settings.pause_all ?? settings.pauseAll ?? false
    };
  }

  function normalizeInputMode(mode) {
    return ["off", "full", "keyboard_only", "mouse_only"].includes(mode) ? mode : "full";
  }

  function inputModeLabel(mode) {
    return t(`input.${normalizeInputMode(mode)}`);
  }

  function keyboardEnabled(settings) {
    const mode = normalizeInputMode(settings?.inputMode);
    return Boolean(settings?.shareKeyboard) && (mode === "full" || mode === "keyboard_only");
  }

  function mouseEnabled(settings) {
    const mode = normalizeInputMode(settings?.inputMode);
    return Boolean(settings?.shareMouse) && (mode === "full" || mode === "mouse_only");
  }

  function effectiveInputMode(settings) {
    const keyboard = keyboardEnabled(settings);
    const mouse = mouseEnabled(settings);
    if (keyboard && mouse) return "full";
    if (keyboard) return "keyboard_only";
    if (mouse) return "mouse_only";
    return "off";
  }

  function controlLabel(controlStatus) {
    const state = controlStatus?.state ?? { state: "local" };
    if (state.state === "remote") {
      return controlStatus?.active_client_name
        ? t("control.remoteNamed", { name: controlStatus.active_client_name })
        : t("control.remote");
    }
    return t("common.local");
  }

  function statusPill(label, tone = "info") {
    return `<span class="pill ${tone}">${escapeHtml(label)}</span>`;
  }

  function channelPill(label, enabled) {
    return `<span class="channel ${enabled ? "on" : ""}">${escapeHtml(label)} ${enabled ? t("common.on") : t("common.off")}</span>`;
  }

  function discoveredAddress(device) {
    const host = preferredAddress(device.addresses) || device.host;
    return formatHostPort(host, device.port);
  }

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

  function formatCode(code) {
    return String(code ?? "").replace(/(\d{3})(\d{3})/, "$1 $2");
  }

  function renderHeader() {
    return `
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
  }

  function renderSidebar(activePage) {
    const links = navItems.map((item) => {
      const active = item.id === activePage ? " active" : "";
      const label = t(item.labelKey);
      return `
        <a class="nav-link${active}" href="${item.href}" title="${escapeHtml(label)}" data-i18n-title="${item.labelKey}">
          <span class="nav-glyph ${item.glyph}" aria-hidden="true"></span>
          <span class="nav-label" data-i18n="${item.labelKey}">${escapeHtml(label)}</span>
        </a>`;
    }).join("");

    return `
      <aside class="sidebar">
        <div class="device-identity">
          <p class="eyebrow" data-i18n="thisDevice">${t("thisDevice")}</p>
          <p class="identity-name" data-sidebar-device-name>${t("common.loading")}</p>
          <p class="identity-meta" id="sidebar-bind">-</p>
        </div>
        <nav class="nav">${links}</nav>
        <div class="sidebar-footer">
          <div class="pill good" style="width:100%; justify-content:center;" data-i18n="common.running">${t("common.running")}</div>
        </div>
      </aside>`;
  }

  async function loadShellStatus() {
    try {
      const info = await invoke("get_info");
      const control = $("shell-control-status");
      const statusLabel = controlLabel(info.control_status);
      if (control) {
        control.textContent = statusLabel;
        control.className = `pill ${statusLabel === t("common.local") ? "info" : "warn"}`;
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

  function initShell({ activePage }) {
    const shell = $("app-shell");
    const main = document.querySelector("[data-app-main]");
    shell.innerHTML = renderHeader();
    main.insertAdjacentHTML("afterbegin", renderSidebar(activePage));
    applyLanguage();
    $("theme-toggle")?.addEventListener("click", () => {
      applyTheme(readTheme() === "dark" ? "light" : "dark");
    });
    loadShellStatus();
    setInterval(loadShellStatus, 3000);
  }

  window.CrabpasteUI = {
    $,
    applyLanguage,
    channelPill,
    controlLabel,
    discoveredAddress,
    escapeHtml,
    effectiveInputMode,
    formatCode,
    formatHostPort,
    initShell,
    inputModeLabel,
    invoke,
    loadShellStatus,
    normalizeInputMode,
    preferredAddress,
    readLanguage,
    renderToggle,
    setLanguage,
    setToggle,
    shareSettings,
    statusPill,
    t
  };
})();
