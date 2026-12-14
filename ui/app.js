// The shell: tabs, banners, status line and theme. Each tab is a module with
// `mount(section, app)`, called once at start; it draws into its <section> and keeps itself
// current through `app.on`.
import * as rotation from "./rotation.js";
import * as mouseLayer from "./mouse_layer.js";
import * as scroll from "./scroll.js";
import * as settings from "./settings.js";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const tabs = { rotation, "mouse-layer": mouseLayer, scroll, settings };
const handlers = {};

// What every tab gets. The Rust side owns the daemon connection; the page keeps no device logic.
const app = {
  // The daemon's last status and settings (src/ipc.rs `Status`, src/config.rs `Config`), null
  // while not connected. `banner` is the reason, null while connected.
  status: null,
  config: null,
  banner: null,
  // Any src/ipc.rs `Request`, such as {type: "select_profile", name: "regular"}. The reply comes
  // as an event; the promise fails while not connected.
  send: (request) => invoke("send", { request }),
  // "status", "config", "banner": after each change (also to null). "key", "layer", "error":
  // the daemon's events as it sends them, such as {column: 3, row: 1, pressed: true}.
  on(name, fn) {
    (handlers[name] ??= []).push(fn);
  },
};

const fire = (name, value) => (handlers[name] ?? []).forEach((fn) => fn(value));
const set = (name, value) => {
  app[name] = value;
  fire(name, value);
};
const apply = (state) => ["banner", "status", "config"].forEach((name) => set(name, state[name]));

function show(id) {
  for (const button of document.querySelectorAll(".tabs button")) {
    button.setAttribute("aria-selected", button.dataset.tab === id);
  }
  for (const section of document.querySelectorAll("main > section")) {
    section.hidden = section.id !== id;
  }
}

function statusLine(s) {
  const device = (connected) =>
    ({ true: "connected", false: "not connected" })[connected] ?? "unknown";
  const profile = { regular: "Regular", voyager_mount: "Voyager mount" }[s?.active_profile];
  const mode = s?.profile_mode === "automatic" ? " (Automatic)" : "";
  return [
    // The daemon's reason (found but not readable) says more than "not connected".
    ["M575", s?.m575_problem ?? device(s?.m575_connected), s?.m575_connected],
    ["Voyager", device(s?.voyager_connected), s?.voyager_connected],
    ["Profile", profile ? profile + mode : "unknown"],
    ["Layer", s?.layer ?? "unknown"],
  ];
}

app.on("banner", (banner) => {
  const element = document.getElementById("banner");
  element.textContent = banner ?? "";
  element.hidden = !banner;
});

app.on("status", (status) => {
  const problem = document.getElementById("config-problem");
  problem.textContent = `Settings file: ${status?.config_problem}`;
  problem.hidden = !status?.config_problem;
  const line = document.getElementById("status");
  line.replaceChildren();
  for (const [name, value, connected] of statusLine(status)) {
    const item = document.createElement("span");
    if (connected !== undefined) {
      const dot = item.appendChild(document.createElement("span"));
      dot.className = connected === true ? "dot on" : "dot";
    }
    item.append(`${name} `);
    item.appendChild(document.createElement("b")).textContent = value;
    line.appendChild(item);
  }
});

// While not connected the theme stays as it was.
app.on("config", (config) => {
  if (config) document.documentElement.dataset.theme = config.appearance.theme;
});

document.querySelector(".tabs").addEventListener("click", (event) => {
  const button = event.target.closest("button");
  if (button) show(button.dataset.tab);
});

for (const [id, tab] of Object.entries(tabs)) tab.mount(document.getElementById(id), app);
for (const name of ["status", "config"]) await listen(name, (event) => set(name, event.payload));
for (const name of ["key", "layer", "error"]) await listen(name, (event) => fire(name, event.payload));
await listen("state", (event) => apply(event.payload));
apply(await invoke("state"));
const start = await invoke("start_tab");
show(start in tabs ? start : "rotation");
