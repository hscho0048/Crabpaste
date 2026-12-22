import { invoke } from "../api.js";
import { language, setLanguage, t } from "../i18n.js";
import { refresh } from "../store.js";
import { $, attempt, escapeHtml, explain, h, setHtml, showToast, toggle } from "../utils.js";

const THEME_KEY = "crabpaste.theme";
const THEMES = ["system", "light", "dark"];

let diagnosticsTimer = null;

export function mount(view) {
  view.innerHTML = `
    <div class="setting-groups">
      <section>
        <h2>${h("settings.mouse")}</h2>
        <div class="settings">
          ${slider("mouse-speed", t("settings.speed"), "", { min: 25, max: 300, step: 5 })}
          ${toggle("match-scale", t("settings.matchScale"), true)}
          ${slider("resistance", t("settings.resistance"), t("settings.resistanceHint"), { min: 0, max: 600, step: 20 })}
          ${toggle("ease-edges", t("settings.easeEdges"), true)}
        </div>
      </section>
      <section>
        <h2>${h("settings.keyboard")}</h2>
        <div class="settings">
          ${choice("keyboard-follow", t("settings.follow"), "", [
            ["motion", t("settings.followMotion")],
            ["click", t("settings.followClick")]
          ])}
          <p class="note">${h("settings.hotkey")}</p>
        </div>
      </section>
      <section>
        <h2>${h("settings.clipboard")}</h2>
        <div class="settings">
          ${toggle("allow-images", t("settings.images"), true)}
        </div>
      </section>
      <section>
        <h2>${h("settings.app")}</h2>
        <div class="settings">
          <label class="setting" for="device-name">
            <span class="setting-text"><span>${h("settings.deviceName")}</span></span>
            <input id="device-name" class="input" maxlength="60" autocomplete="off" spellcheck="false"/>
          </label>
          ${toggle("close-to-tray", t("settings.tray"), true)}
          ${toggle("autostart", t("settings.autostart"), false)}
          ${choice("language", t("settings.language"), "", [["ko", "한국어"], ["en", "English"]])}
          ${choice("theme", t("settings.theme"), "", THEMES.map((theme) => [theme, t(`settings.theme.${theme}`)]))}
        </div>
      </section>
      <details id="diagnostics">
        <summary>${h("settings.diagnostics")}</summary>
        <div id="diagnostics-body"></div>
      </details>
    </div>`;

  bindSlider("mouse-speed", (value) => `${value}%`, (value) => save({ mouseSpeedPercent: value }));
  bindSlider("resistance", (value) => (value === 0 ? t("settings.none") : `${value}px`), (value) => save({ edgeResistancePx: value }));
  bindToggle("match-scale", (on) => save({ matchDisplayScale: on }));
  bindToggle("ease-edges", (on) => save({ easeEdges: on }));
  bindToggle("allow-images", (on) => save({ allowImages: on }));
  bindToggle("close-to-tray", (on) => save({ closeToTray: on }));
  bindChoice("keyboard-follow", (value) => save({ keyboardFollow: value }));
  bindChoice("language", (value) => {
    setLanguage(value);
    document.dispatchEvent(new CustomEvent("crabpaste:language"));
  });
  bindChoice("theme", applyTheme);
  $("device-name").addEventListener("change", saveName);
  $("device-name").addEventListener("keydown", (event) => {
    if (event.key === "Enter") event.target.blur();
  });

  pick("language", language());
  pick("theme", savedTheme());
  bindAutostart();
  $("diagnostics").addEventListener("toggle", watchDiagnostics);
}

export function render(snapshot) {
  const { tuning } = snapshot;
  setSlider("mouse-speed", snapshot.mouse_speed_percent);
  setSlider("resistance", tuning.edge_resistance_px);
  $("match-scale").checked = tuning.match_display_scale;
  $("ease-edges").checked = tuning.ease_edges;
  $("allow-images").checked = snapshot.allow_images;
  $("close-to-tray").checked = snapshot.close_to_tray;
  pick("keyboard-follow", tuning.keyboard_follow);
  if (document.activeElement !== $("device-name")) $("device-name").value = snapshot.device.device_name;
}

function save(update) {
  return attempt(async () => {
    await invoke("update_preferences", { update });
    await refresh();
  });
}

function saveName() {
  const name = $("device-name").value.trim();
  if (name) save({ deviceName: name });
  else refresh();
}

// ---- controls ------------------------------------------------------------

function slider(id, label, hint, { min, max, step }) {
  return `
    <label class="setting" for="${id}">
      <span class="setting-text"><span>${escapeHtml(label)}</span>${hint ? `<small>${escapeHtml(hint)}</small>` : ""}</span>
      <span class="slider"><input id="${id}" type="range" min="${min}" max="${max}" step="${step}"/><output id="${id}-value"></output></span>
    </label>`;
}

const formats = {};

function bindSlider(id, format, commit) {
  formats[id] = format;
  const input = $(id);
  input.addEventListener("input", () => showSliderValue(id));
  input.addEventListener("change", () => commit(Number(input.value)));
}

function setSlider(id, value) {
  // Never moves under the user's hand.
  if (!$(id).matches(":active")) {
    $(id).value = value;
    showSliderValue(id);
  }
}

function showSliderValue(id) {
  $(`${id}-value`).textContent = formats[id](Number($(id).value));
}

function bindToggle(id, commit) {
  $(id).addEventListener("change", () => commit($(id).checked));
}

function choice(id, label, hint, options) {
  return `
    <fieldset class="setting" id="${id}">
      <legend class="setting-text"><span>${escapeHtml(label)}</span>${hint ? `<small>${escapeHtml(hint)}</small>` : ""}</legend>
      <span class="segments">${options.map(([value, text]) => `
        <label><input type="radio" name="${id}" value="${value}"/><span>${escapeHtml(text)}</span></label>`).join("")}</span>
    </fieldset>`;
}

function bindChoice(id, commit) {
  $(id).addEventListener("change", (event) => commit(event.target.value));
}

function pick(id, value) {
  const input = $(id).querySelector(`input[value="${value}"]`);
  if (input) input.checked = true;
}

// ---- theme and startup ---------------------------------------------------

function savedTheme() {
  try {
    const theme = localStorage.getItem(THEME_KEY);
    return THEMES.includes(theme) ? theme : "system";
  } catch {
    return "system";
  }
}

function applyTheme(theme) {
  try {
    localStorage.setItem(THEME_KEY, theme);
  } catch {
    // Applies until the app is closed.
  }
  const dark = theme === "dark" || (theme === "system" && matchMedia("(prefers-color-scheme: dark)").matches);
  document.documentElement.dataset.theme = dark ? "dark" : "light";
}

async function bindAutostart() {
  const input = $("autostart");
  input.disabled = true;
  try {
    const enabled = await invoke("get_autostart");
    if (!input.isConnected) return;
    input.checked = enabled;
    input.disabled = false;
  } catch {
    return;
  }
  input.addEventListener("change", async () => {
    try {
      await invoke("set_autostart", { enabled: input.checked });
    } catch (error) {
      input.checked = !input.checked;
      showToast(explain(error), true);
    }
  });
}

// ---- diagnostics ---------------------------------------------------------

function watchDiagnostics() {
  clearInterval(diagnosticsTimer);
  if (!$("diagnostics")?.open) return;
  renderDiagnostics();
  diagnosticsTimer = setInterval(renderDiagnostics, 1000);
}

async function renderDiagnostics() {
  if (!$("diagnostics")?.open) {
    clearInterval(diagnosticsTimer);
    return;
  }
  try {
    const { platform, counters, recent } = await invoke("get_input_debug");
    const cursor = platform.current_mouse_position;
    const facts = [
      ["capture", platform.capture_thread_running],
      ["blocking", `${platform.block_keyboard} / ${platform.block_mouse}`],
      ["desktop", platform.input_desktop_name ?? "-"],
      ["cursor", cursor ? `${cursor.x}, ${cursor.y}` : "-"],
      ["sent", `${counters.local_keyboard_sent} / ${counters.local_mouse_sent}`],
      ["received", `${counters.remote_keyboard_injected} / ${counters.remote_mouse_injected}`],
      ["dropped", `${counters.remote_keyboard_dropped} / ${counters.remote_mouse_dropped}`]
    ];
    // Keys are left out on purpose: this may end up in a screenshot.
    const events = recent.slice(-12).reverse().map((entry) =>
      `<li><time>${new Date(entry.timestamp_ms).toLocaleTimeString()}</time> ${escapeHtml(entry.stage)} <small>${escapeHtml(entry.event_kind)} ${escapeHtml(entry.note)}</small></li>`);
    setHtml($("diagnostics-body"), `
      <dl class="facts">${facts.map(([key, value]) => `<dt>${h(`diagnostics.${key}`)}</dt><dd>${escapeHtml(value)}</dd>`).join("")}</dl>
      <ul class="events">${events.join("")}</ul>`);
  } catch (error) {
    setHtml($("diagnostics-body"), `<p class="problem">${escapeHtml(explain(error))}</p>`);
  }
}
