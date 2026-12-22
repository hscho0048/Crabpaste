import en from "./locales/en.js";
import ko from "./locales/ko.js";

const LANGUAGE_KEY = "crabpaste.language";
const locales = { en, ko };

let current = readSaved() ?? (navigator.language?.toLowerCase().startsWith("ko") ? "ko" : "en");

function readSaved() {
  try {
    const saved = localStorage.getItem(LANGUAGE_KEY);
    return locales[saved] ? saved : null;
  } catch {
    return null;
  }
}

export function language() {
  return current;
}

export function setLanguage(next) {
  current = locales[next] ? next : "en";
  try {
    localStorage.setItem(LANGUAGE_KEY, current);
  } catch {
    // The choice then lasts until the app is closed.
  }
}

export function t(key, values = {}) {
  const template = locales[current][key] ?? locales.en[key] ?? key;
  return template.replace(/\{(\w+)\}/g, (_, name) => String(values[name] ?? ""));
}

export function hasText(key) {
  return key in locales.en;
}
