// Scroll tab: the scroll key (press to pick), the speed, and why scrolling is idle.
import { idleLine, keyRow, numberField, showValue } from "./mouse_layer.js";

export function mount(section, app) {
  section.innerHTML = `
    <div class="column">
      <h1>Scroll</h1>
      <p class="intro">While the scroll key is held, rolling the ball scrolls (up, down, left,
        right) instead of moving the cursor, turned by the angle in force. Clicks still work.</p>
      <p class="idle" hidden></p>
      <div class="card">
        <div class="row" id="scroll-key">
          <div>
            <div class="name">Scroll key</div>
            <div class="hint">A key that types nothing ("None" in Oryx).</div>
            <div class="hint why" hidden>Pick needs the Voyager connected.</div>
          </div>
        </div>
        <div class="row">
          <div>
            <div class="name">Speed</div>
            <div class="hint">How far a roll scrolls, from 0.01 to 100.</div>
          </div>
          <input class="field" type="number" min="0.01" max="100" step="any" required
            aria-label="Speed">
        </div>
      </div>
    </div>`;
  const speed = section.querySelector("input");
  const settings = () => app.config.scroll;
  // `set_config` replaces the whole section.
  const save = (change) =>
    app.send({ type: "set_config", section: { scroll: { ...settings(), ...change } } });

  numberField(speed, () => settings().speed, (n) => save({ speed: n }));
  keyRow(section.querySelector("#scroll-key"), app, () => settings().key, (key) => save({ key }));

  app.on("config", (config) => {
    speed.disabled = !config;
    if (config) showValue(speed, config.scroll.speed);
  });
  const idle = section.querySelector(".idle");
  app.on("status", (status) => idleLine(idle, status?.scroll_idle));
}
