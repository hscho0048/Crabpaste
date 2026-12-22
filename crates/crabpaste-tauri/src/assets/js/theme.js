// Runs before the first paint, so a dark window never flashes white.
(() => {
  let choice = null;
  try {
    choice = localStorage.getItem("crabpaste.theme");
  } catch {
    // Storage can be unavailable; follow the system then.
  }
  const dark = choice === "dark" || (choice !== "light" && matchMedia("(prefers-color-scheme: dark)").matches);
  document.documentElement.dataset.theme = dark ? "dark" : "light";
})();
