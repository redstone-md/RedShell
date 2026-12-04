// Runs before the stylesheet: index.html ships <html class="dark">, and this removes the class
// when the stored appearance (src/state/prefs.ts) or the system asks for light, so the app
// never flashes the wrong theme. External because the CSP allows no inline script.
(function () {
  var appearance = "system";
  try {
    var stored = JSON.parse(localStorage.getItem("redshell:prefs") || "null");
    if (stored && stored.state && stored.state.appearance) appearance = stored.state.appearance;
  } catch (_) {
    // Storage blocked or unreadable: follow the system.
  }
  var light =
    appearance === "light" ||
    (appearance === "system" && window.matchMedia("(prefers-color-scheme: light)").matches);
  if (light) document.documentElement.classList.remove("dark");
})();
