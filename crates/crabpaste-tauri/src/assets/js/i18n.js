import en from "./locales/en.js";
import ko from "./locales/ko.js";

const LANGUAGE_KEY = "crabpaste.language";
const locales = { en, ko };

let currentLang = "en";
try {
  currentLang = localStorage.getItem(LANGUAGE_KEY) === "ko" ? "ko" : "en";
} catch {
  currentLang = "en";
}

export function readLanguage() {
  return currentLang;
}

export function t(key, values = {}) {
  const template = locales[currentLang]?.[key] ?? locales.en[key] ?? key;
  return template.replace(/\{(\w+)\}/g, (_, name) => String(values[name] ?? ""));
}

export function applyLanguage(root = document) {
  document.documentElement.lang = currentLang;
  root.querySelectorAll("[data-i18n]").forEach((node) => {
    node.textContent = t(node.dataset.i18n);
  });
  root.querySelectorAll("[data-i18n-placeholder]").forEach((node) => {
    node.setAttribute("placeholder", t(node.dataset.i18nPlaceholder));
  });
  root.querySelectorAll("[data-i18n-title]").forEach((node) => {
    node.setAttribute("title", t(node.dataset.i18nTitle));
  });
}

export function setLanguage(language) {
  currentLang = language === "ko" ? "ko" : "en";
  try {
    localStorage.setItem(LANGUAGE_KEY, currentLang);
  } catch {
    // Ignore storage quota/privacy-mode errors.
  }
  applyLanguage();
  document.dispatchEvent(new CustomEvent("crabpaste:language-changed", { detail: { language: currentLang } }));
}
