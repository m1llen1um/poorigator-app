// Mouse layer tab: the layer, the hold key (press to pick), delay and threshold, and why the
// feature is idle. `keyRow`, `numberField` and `idleLine` are shared with the Scroll tab.

// The pick in progress, at most one across both tabs: the function that cancels it. Leaving the
// tab cancels it too. Losing window focus does not: under Hyprland focus follows the mouse, and
// the M575 sits on the Voyager, so a nudge of the ball while reaching for the key would cancel.
let cancel = null;
document.addEventListener("keydown", (event) => event.key === "Escape" && cancel?.());
document.querySelector(".tabs").addEventListener("click", () => cancel?.());

// A key setting in `row` (a `.row` whose text part has a `.why` line): "column C, row R" or
// "None", Pick and Clear. Pick waits for the next key pressed on the Voyager and saves it;
// Pick again or Esc cancels. `get()` is the saved key, `save(key)` sends a new one or null.
export function keyRow(row, app, get, save) {
  row.insertAdjacentHTML(
    "beforeend",
    `<div class="pick">
      <span class="chip"></span>
      <button class="button">Pick</button>
      <button class="button">Clear</button>
    </div>`,
  );
  const chip = row.querySelector(".chip");
  const why = row.querySelector(".why");
  const [pick, clear] = row.querySelectorAll(".pick button");
  let waiting = false;
  let from = 0;

  const show = () => {
    const ready = app.config !== null && app.status?.voyager_connected === true;
    if (waiting && !ready) stop();
    const key = app.config && get();
    chip.textContent = waiting
      ? "Press the key on the Voyager"
      : key
        ? `column ${key.column}, row ${key.row}`
        : "None";
    chip.classList.toggle("waiting", waiting);
    chip.classList.toggle("none", !waiting && !key);
    pick.textContent = waiting ? "Cancel" : "Pick";
    pick.disabled = !ready;
    clear.disabled = !key;
    why.hidden = !app.config || ready;
  };
  function stop() {
    waiting = false;
    if (cancel === stop) cancel = null;
    show();
  }

  pick.onclick = (event) => {
    if (waiting) return stop();
    cancel?.();
    waiting = true;
    cancel = stop;
    // Enter on a focused Pick clicks on key down, and that same press reaches the daemon a few
    // ms later: skip it.
    from = event.detail === 0 ? performance.now() + 300 : 0;
    // The picked key may type Enter or Space on release, which would click a focused Pick again.
    pick.blur();
    show();
  };
  clear.onclick = () => {
    cancel?.();
    save(null);
  };
  app.on("key", ({ column, row, pressed }) => {
    if (!waiting || !pressed || performance.now() < from) return;
    stop();
    save({ column, row });
  });
  app.on("config", show);
  app.on("status", show);
}

// A number box saved when left or on Enter, if its min, max and step allow the value; otherwise
// the saved value comes back.
export function numberField(input, get, save) {
  input.onchange = () => {
    if (input.validity.valid) save(input.valueAsNumber);
    else input.value = get() ?? "";
  };
}

// Shows a saved value, unless the box is being edited.
export function showValue(input, value) {
  if (document.activeElement !== input) input.value = value ?? "";
}

// "Idle: <the daemon's reason>." while a feature cannot work.
export function idleLine(element, reason) {
  element.textContent = reason ? `Idle: ${reason}.` : "";
  element.hidden = !reason;
}

export function mount(section, app) {
  section.innerHTML = `
    <div class="column">
      <h1>Mouse layer</h1>
      <p class="intro">Moving the ball switches the Voyager to the mouse layer. It switches back
        once the ball has been still for the delay, unless the hold key is down.</p>
      <p class="idle" hidden></p>
      <div class="card">
        <div class="row">
          <div>
            <div class="name">Mouse layer</div>
            <div class="hint">Its number, counting from 0 in Oryx's order.</div>
          </div>
          <input class="field" type="number" min="0" max="31" required aria-label="Mouse layer number"
            placeholder="number">
          <input class="switch" type="checkbox" aria-label="Mouse layer on">
        </div>
        <div class="row" id="hold-key">
          <div>
            <div class="name">Hold key</div>
            <div class="hint">Optional. Held, it keeps the layer on.</div>
            <div class="hint why" hidden>Pick needs the Voyager connected.</div>
          </div>
        </div>
        <div class="row">
          <div>
            <div class="name">Delay</div>
            <div class="hint">How long the layer stays after the ball stops.</div>
          </div>
          <span class="with-unit"><input class="field" type="number" min="0" max="5000" required
            aria-label="Delay in milliseconds"> ms</span>
        </div>
        <div class="row">
          <div>
            <div class="name">Threshold</div>
            <div class="hint">How far the ball must move within 100 ms to switch the layer. Raise it
              if a bump switches it.</div>
          </div>
          <input class="field" type="number" min="0" max="1000" required aria-label="Threshold">
        </div>
      </div>
    </div>`;
  const [layer, on, delay, threshold] = section.querySelectorAll("input");
  const settings = () => app.config.mouse_layer;
  // `set_config` replaces the whole section.
  const save = (change) =>
    app.send({ type: "set_config", section: { mouse_layer: { ...settings(), ...change } } });

  // Turned on without a number, it waits for one: layer 0 (the base layer) is never a guess.
  on.onchange = () => {
    layer.disabled = !on.checked;
    if (!on.checked) save({ layer: null });
    else if (layer.value !== "" && layer.validity.valid) save({ layer: layer.valueAsNumber });
    else layer.focus();
  };
  numberField(layer, () => settings().layer, (n) => save({ layer: n }));
  numberField(delay, () => settings().delay_ms, (n) => save({ delay_ms: n }));
  numberField(threshold, () => settings().threshold, (n) => save({ threshold: n }));
  keyRow(section.querySelector("#hold-key"), app, () => settings().key, (key) => save({ key }));

  app.on("config", (config) => {
    const s = config?.mouse_layer;
    for (const input of [on, delay, threshold]) input.disabled = !s;
    layer.disabled = s?.layer == null;
    if (!s) return;
    on.checked = s.layer != null;
    // Off keeps the last number shown, so turning it on again brings it back.
    if (s.layer != null) showValue(layer, s.layer);
    showValue(delay, s.delay_ms);
    showValue(threshold, s.threshold);
  });
  const idle = section.querySelector(".idle");
  app.on("status", (status) => idleLine(idle, status?.mouse_layer_idle));
}
