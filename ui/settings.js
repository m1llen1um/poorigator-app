// Settings tab: the theme, saved as `[appearance] theme` through `set_config`. The daemon sends
// the new settings to every open window, and each one follows (app.js).
const sun = `<svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="4"/>
  <path d="M12 2.5v2M12 19.5v2M2.5 12h2M19.5 12h2M5.3 5.3l1.4 1.4M17.3 17.3l1.4 1.4M5.3 18.7l1.4-1.4M17.3 6.7l1.4-1.4"/></svg>`;
const moon = `<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M19.5 14.5A7.5 7.5 0 0 1 9.5 4.5a8 8 0 1 0 10 10z"/></svg>`;

export function mount(section, app) {
  section.innerHTML = `
    <div class="column">
      <h1>Settings</h1>
      <p class="intro">How the poorigator window looks.</p>
      <h2>Appearance</h2>
      <div class="card">
        <div class="row">
          <div>
            <div class="name">Theme</div>
            <div class="hint">Every open poorigator window follows.</div>
          </div>
          <div class="segmented" role="radiogroup" aria-label="Theme">
            <button role="radio" data-theme="light">${sun}Light</button>
            <button role="radio" data-theme="dark">${moon}Dark</button>
          </div>
        </div>
      </div>
    </div>`;
  const buttons = section.querySelectorAll(".segmented button");
  for (const button of buttons) {
    button.onclick = () =>
      app.send({ type: "set_config", section: { appearance: { theme: button.dataset.theme } } });
  }
  app.on("config", (config) => {
    for (const button of buttons) {
      button.setAttribute("aria-checked", config?.appearance.theme === button.dataset.theme);
      button.disabled = !config;
    }
  });
}
