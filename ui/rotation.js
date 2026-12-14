// Rotation tab: the M575 dial (card 10's behaviour), the two profiles, and Manual / Automatic
// with the delay before "regular" (card 22).
const titles = { regular: "Regular", voyager_mount: "Voyager mount" };
const wrap = (degrees) => ((degrees % 360) + 360) % 360;
// libinput turns the scroll wheel the other way between 160 and 220 degrees.
const wheelFlipped = (degrees) => degrees >= 160 && degrees <= 220;

// A tick every 15 degrees around the dial, longer at the quarters.
const ticks = Array.from({ length: 24 }, (_, i) =>
  i % 6
    ? `<line class="tick" y1="-122" y2="-117" transform="rotate(${i * 15})"/>`
    : `<line class="tick major" y1="-122" y2="-111" transform="rotate(${i * 15})"/>`,
).join("");

// The M575 from above, front up, turned around its ball at 0,0. The arrow is its front.
const m575 = `
  <path class="body" d="M-30 -48C-22.8 -59.2 -7.5 -60 5 -62C17.5 -64 33.3 -63.3 45 -60C56.7 -56.7
    68.2 -52 75 -42C81.8 -32 84.5 -15.3 86 0C87.5 15.3 87.5 34.7 84 50C80.5 65.3 74.8 83 65 92C55.2
    101 38.3 104 25 104C11.7 104 -5.2 101 -15 92C-24.8 83 -30.2 64.5 -34 50C-37.8 35.5 -38.7 21.3
    -38 5C-37.3 -11.3 -37.2 -36.8 -30 -48Z"/>
  <path class="edge" d="M22 -12Q55 -4 84 -14M48 -59V-12"/>
  <rect class="wheel" x="44" y="-52" width="8" height="20" rx="4"/>
  <circle class="socket" r="25"/>
  <circle class="ball" r="20"/>
  <path class="needle" d="M0 0V-62"/>
  <path class="head" d="M0 -72L-7 -58H7Z"/>
  <circle class="head" r="3.5"/>
  <text class="north" y="-86">N</text>`;

export function mount(section, app) {
  section.innerHTML = `
    <div class="column rotation">
      <h1>Rotation</h1>
      <p class="intro">Turns the cursor movement to match the angle the M575 sits at.</p>
      <h2>Profile</h2>
      <div class="card">
        <div class="row">
          <div>
            <div class="name">Active profile</div>
            <div class="hint" data-profile-hint>Picking one applies its saved angle.</div>
          </div>
          <div class="segmented" role="radiogroup" aria-label="Active profile">
            <button role="radio" data-profile="regular">Regular<span class="degrees"></span></button>
            <button role="radio" data-profile="voyager_mount">Voyager mount<span class="degrees"></span></button>
          </div>
        </div>
        <div class="row">
          <div>
            <div class="name">Angle</div>
            <div class="hint">Drag around the ball or type degrees: the cursor turns at once.
              The arrow is the M575's front.</div>
            <label class="unit"><input class="field" type="number" step="1" data-angle
              aria-label="Angle in degrees">degrees</label>
            <p class="note" hidden>Between 160 and 220 degrees the scroll wheel turns the other
              way (libinput).</p>
            <p class="problem" hidden></p>
            <div class="buttons">
              <button class="button" data-save>Save</button>
              <button class="button" data-revert>Revert</button>
            </div>
          </div>
          <svg class="dial" viewBox="-130 -130 260 260" aria-hidden="true">
            <circle class="ring" r="122"/>${ticks}<g class="m575">${m575}</g>
          </svg>
        </div>
      </div>
      <h2>Profile switching</h2>
      <div class="card">
        <div class="row">
          <div>
            <div class="name">Mode</div>
            <div class="hint">Automatic: the Voyager plugged in picks Voyager mount, unplugged
              picks Regular.</div>
          </div>
          <div class="segmented" role="radiogroup" aria-label="Profile switching">
            <button role="radio" data-mode="manual">Manual</button>
            <button role="radio" data-mode="automatic">Automatic</button>
          </div>
        </div>
        <div class="row" data-delay-row hidden>
          <div>
            <div class="name">Return to regular after</div>
            <div class="hint">A flash takes about 14 s; a longer delay keeps Voyager mount
              through it.</div>
          </div>
          <label class="unit"><input class="field" type="number" min="0" max="600" step="1"
            data-delay aria-label="Return to regular after, in seconds">seconds</label>
        </div>
      </div>
    </div>`;
  const $ = (selector) => section.querySelector(selector);
  const [dial, turned, north] = [$(".dial"), $(".m575"), $(".north")];
  const [angle, delay, delayRow] = [$("[data-angle]"), $("[data-delay]"), $("[data-delay-row]")];
  const [save, revert, note, problem] = [$("[data-save]"), $("[data-revert]"), $(".note"), $(".problem")];
  const profileButtons = section.querySelectorAll("[data-profile]");
  const modeButtons = section.querySelectorAll("[data-mode]");
  // The last angle sent while dragging, so the dial never waits for the daemon's reply.
  let dragging = null;
  // Fields being typed in: a pushed status (a layer change) must not overwrite them.
  const editing = new Set();

  const ready = () => Boolean(app.status && app.config);
  const active = () => app.status.active_profile;
  const saved = () => app.config.profiles[active()];
  const shown = () => dragging ?? app.status.angle ?? saved();
  const setProfiles = (change) =>
    app.send({ type: "set_config", section: { profiles: { ...app.config.profiles, ...change } } });

  // Turning to the shown angle again sends nothing, so a drag sends one set_angle per degree.
  function turn(degrees) {
    const to = wrap(degrees);
    if (to !== shown()) app.send({ type: "set_angle", degrees: to, preview: true });
    return to;
  }

  // Whole degrees clockwise from straight up around the ball (the dial's centre); none near the
  // centre, where the angle jumps.
  function drag(event) {
    const box = dial.getBoundingClientRect();
    const x = event.clientX - box.left - box.width / 2;
    const y = event.clientY - box.top - box.height / 2;
    if (Math.hypot(x, y) < 8) return;
    dragging = turn(Math.round((Math.atan2(x, -y) * 180) / Math.PI));
    render();
  }
  dial.onpointerdown = (event) => {
    if (!ready()) return;
    dial.setPointerCapture(event.pointerId);
    drag(event);
  };
  dial.onpointermove = (event) => dial.hasPointerCapture(event.pointerId) && drag(event);
  dial.onlostpointercapture = () => {
    dragging = null;
    render();
  };

  // A typed value applies on Enter or when the field loses focus.
  function field(input, apply) {
    input.oninput = () => editing.add(input);
    input.onchange = () => {
      editing.delete(input);
      if (ready() && Number.isFinite(input.valueAsNumber)) apply(input.valueAsNumber);
      render();
    };
    input.onblur = () => {
      editing.delete(input);
      render();
    };
  }
  field(angle, (degrees) => turn(Math.round(degrees)));
  field(delay, (seconds) => {
    const ms = Math.round(seconds * 1000);
    if (ms >= 0 && ms <= 600000) setProfiles({ return_delay_ms: ms }); // config::RETURN_DELAY_MS
  });

  for (const button of profileButtons) {
    button.onclick = () => app.send({ type: "select_profile", name: button.dataset.profile });
  }
  for (const button of modeButtons) button.onclick = () => setProfiles({ mode: button.dataset.mode });
  save.onclick = () => app.send({ type: "save_profile", name: active(), degrees: shown() });
  revert.onclick = () => app.send({ type: "select_profile", name: active() });

  function render() {
    const on = ready();
    for (const control of section.querySelectorAll("button, input")) control.disabled = !on;
    dial.classList.toggle("off", !on);
    if (!on) return; // the last values stay, dimmed; the banner says why
    const { status, config } = app;
    const degrees = shown();
    turned.setAttribute("transform", `rotate(${degrees})`);
    north.setAttribute("transform", `rotate(${-degrees} 0 -86)`); // N stays upright
    if (!editing.has(angle)) angle.value = degrees;
    for (const button of profileButtons) {
      const name = button.dataset.profile;
      button.setAttribute("aria-checked", name === status.active_profile);
      button.lastElementChild.textContent = `${config.profiles[name]}°`;
    }
    $("[data-profile-hint]").textContent =
      config.profiles.mode === "automatic"
        ? "A pick holds until the Voyager is plugged in or out."
        : "Picking one applies its saved angle.";
    const unsaved = degrees !== saved();
    save.textContent = `Save to ${titles[status.active_profile]}`;
    save.disabled = revert.disabled = !unsaved;
    note.hidden = !wheelFlipped(degrees);
    problem.textContent = status.rotation_problem ?? "";
    problem.hidden = !status.rotation_problem;
    for (const button of modeButtons) {
      button.setAttribute("aria-checked", button.dataset.mode === config.profiles.mode);
    }
    delayRow.hidden = config.profiles.mode !== "automatic";
    if (!editing.has(delay)) delay.value = config.profiles.return_delay_ms / 1000;
  }
  app.on("status", render);
  app.on("config", render);
  render();
}
