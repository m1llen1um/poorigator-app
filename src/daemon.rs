//! The background part. One core thread owns all state and reads one channel; every other thread
//! (socket clients, the Hyprland reload listener, the devices later) only sends `Msg`s into it.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use evdev::{EventSummary, RelativeAxisCode};
use signal_hook::consts::{SIGINT, SIGTERM};
use signal_hook::iterator::Signals;
use zapp_core::HidEvent;

use crate::config::{self, Config, ProfileMode, Section};
use crate::devices::{m575, voyager};
use crate::ipc::{self, Event, Profile, Request, Status};
use crate::mouse_layer::MouseLayer;
use crate::rotation::{self, Hyprland};
use crate::scroll::{self, Scroll};

/// Where the daemon keeps its files. Tests point these at a temporary folder.
pub struct Paths {
    pub config: PathBuf,
    pub socket: PathBuf,
    /// Hyprland's socket folder, `None` outside a Hyprland session.
    pub hyprland: Option<PathBuf>,
}

impl Paths {
    pub fn from_env() -> Result<Paths, String> {
        Ok(Paths {
            config: config::path()?,
            socket: ipc::socket_path()?,
            hyprland: rotation::hyprland_dir(),
        })
    }
}

/// Everything that reaches the core. A new source adds a variant here and an arm in
/// `Core::handle`.
pub enum Msg {
    Connected {
        client: usize,
        stream: UnixStream,
    },
    Request {
        client: usize,
        request: Request,
    },
    BadLine {
        client: usize,
        error: String,
    },
    Disconnected {
        client: usize,
    },
    HyprlandReloaded,
    /// The M575's state, sent on every (re)scan: `file` (a handle to grab it through) while it is
    /// open, else `problem` says why a found M575 is not open.
    M575 {
        file: Option<Box<evdev::Device>>,
        problem: Option<String>,
    },
    /// The ball, the wheel and the buttons (`EV_REL`, `EV_KEY`).
    M575Input(evdev::InputEvent),
    /// A connection to the Voyager is open; it ends with `Voyager(HidEvent::Disconnected)`.
    VoyagerConnected,
    Voyager(HidEvent),
    /// SIGTERM or SIGINT: the core loop ends.
    Stop,
}

/// Runs until SIGTERM or SIGINT. Fails when another daemon answers on the socket.
pub fn run(paths: &Paths) -> Result<(), String> {
    // Caught before the socket answers, so a daemon seen running always stops cleanly.
    let mut signals =
        Signals::new([SIGTERM, SIGINT]).map_err(|e| format!("cannot catch SIGTERM: {e}"))?;
    let listener = bind(&paths.socket)?;
    eprintln!("poorigator daemon: listening on {}", paths.socket.display());
    let (config, problem) = config::load_or_create(&paths.config);
    if let Some(problem) = &problem {
        eprintln!("poorigator daemon: {problem}");
    }
    let (tx, rx) = mpsc::channel();
    let stop = tx.clone();
    thread::spawn(move || {
        for _ in signals.forever() {
            let _ = stop.send(Msg::Stop);
        }
    });
    if let Some(dir) = paths.hyprland.clone() {
        let tx = tx.clone();
        thread::spawn(move || {
            rotation::watch_reloads(&dir, || tx.send(Msg::HyprlandReloaded).is_ok())
        });
    }
    // Tests set it, so a test daemon never opens the real devices.
    let watch = std::env::var_os("POORIGATOR_NO_DEVICES").is_none();
    let voyager = watch.then(|| {
        let (usb_id, core) = (config.m575.usb_id.clone(), tx.clone());
        thread::spawn(move || m575::watch(usb_id, core));
        voyager::start(tx.clone())
    });
    thread::spawn(move || accept(listener, tx));
    let hyprland = rotation::Socket(paths.hyprland.clone());
    let mut core = Core::new(config, paths.config.clone(), problem, hyprland);
    core.voyager = voyager;
    if watch {
        match scroll::virtual_device() {
            Ok(device) => core.scroll.out = Some(Box::new(device)),
            Err(e) => core.scroll_problem = Some(format!("cannot create its virtual device: {e}")),
        }
    }
    core.status.m575_connected = watch.then_some(false);
    core.status.voyager_connected = watch.then_some(false);
    core.run(rx);
    Ok(())
}

/// Binds the socket unless another daemon answers on it. A stale socket file is replaced.
fn bind(path: &Path) -> Result<UnixListener, String> {
    if UnixStream::connect(path).is_ok() {
        return Err(format!(
            "another poorigator daemon is already running ({} answers)",
            path.display()
        ));
    }
    let _ = std::fs::remove_file(path);
    UnixListener::bind(path).map_err(|e| format!("cannot listen on {}: {e}", path.display()))
}

fn accept(listener: UnixListener, core: Sender<Msg>) {
    for (client, stream) in listener.incoming().enumerate() {
        let Ok((stream, reader)) = stream.and_then(|s| Ok((s.try_clone()?, s))) else {
            continue;
        };
        // A window that stops reading must not stall the core: its writes fail and it is dropped.
        let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
        if core.send(Msg::Connected { client, stream }).is_err() {
            return;
        }
        let core = core.clone();
        thread::spawn(move || read_requests(client, reader, core));
    }
}

fn read_requests(client: usize, stream: UnixStream, core: Sender<Msg>) {
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { break };
        let msg = match serde_json::from_str(&line) {
            Ok(request) => Msg::Request { client, request },
            Err(e) => Msg::BadLine {
                client,
                error: e.to_string(),
            },
        };
        if core.send(msg).is_err() {
            return;
        }
    }
    let _ = core.send(Msg::Disconnected { client });
}

struct Core<H> {
    config: Config,
    config_path: PathBuf,
    /// The pushed status, except the fields `status()` derives from the settings.
    status: Status,
    windows: HashMap<usize, UnixStream>,
    hyprland: H,
    /// Switches the Voyager's layer. `None` when the devices are not watched.
    voyager: Option<voyager::Commands>,
    mouse_layer: MouseLayer,
    scroll: Scroll,
    /// Why scrolling cannot work even with the key picked (no virtual device).
    scroll_problem: Option<String>,
    /// Automatic: when "regular" is due, the Voyager having gone away (F2).
    regular_at: Option<Instant>,
}

impl<H: Hyprland> Core<H> {
    /// Applies the "regular" angle: every start is "regular" (F2).
    fn new(config: Config, config_path: PathBuf, problem: Option<String>, hyprland: H) -> Self {
        let mut core = Core {
            config_path,
            status: Status {
                config_problem: problem,
                ..Status::default()
            },
            windows: HashMap::new(),
            hyprland,
            voyager: None,
            mouse_layer: MouseLayer::new(config.mouse_layer.clone()),
            scroll: Scroll::default(),
            scroll_problem: None,
            regular_at: None,
            config,
        };
        core.apply(core.config.profiles.regular);
        core
    }

    /// The mouse layer's delay and the automatic profile's are `recv_timeout` deadlines.
    fn run(mut self, rx: Receiver<Msg>) {
        loop {
            // Checked every turn, so a busy channel cannot hold a switch back.
            let next = self.tick(Instant::now());
            let wait = next.map_or(Duration::MAX, |d| {
                d.saturating_duration_since(Instant::now())
            });
            match rx.recv_timeout(wait) {
                Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(msg) => self.handle(msg),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        // Leave the Voyager on its own layer (card 18); dropping `self.scroll` lets the M575 go.
        self.set_layer(self.mouse_layer.stop());
        if let Some(voyager) = self.voyager.take() {
            voyager.close();
        }
    }

    /// Acts on the deadlines that passed by `now`; returns the next one.
    fn tick(&mut self, now: Instant) -> Option<Instant> {
        let back = self.mouse_layer.tick(now);
        self.set_layer(back);
        if self.regular_at.is_some_and(|at| now >= at) {
            self.regular_at = None;
            self.switch(Profile::Regular);
            self.push_status();
        }
        self.mouse_layer
            .deadline()
            .into_iter()
            .chain(self.regular_at)
            .min()
    }

    fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Connected { client, stream } => {
                self.windows.insert(client, stream);
                let hello = Event::Hello {
                    version: ipc::PROTOCOL_VERSION,
                };
                self.send(client, &hello);
            }
            Msg::Request { client, request } => {
                let asked = matches!(request, Request::GetConfig);
                let reply = self.answer(client, request);
                // Every window edits its own copy of the settings and sends back whole sections:
                // a change by one window must reach the others, or their next edit undoes it.
                if !asked && matches!(reply, Event::Config(_)) {
                    let line = ipc::line(&reply);
                    self.windows
                        .retain(|&id, stream| id == client || write_or_close(stream, &line));
                }
                self.send(client, &reply);
            }
            Msg::BadLine { client, error } => {
                let message = format!("bad request: {error}");
                self.send(client, &Event::Error { message });
            }
            Msg::Disconnected { client } => {
                self.windows.remove(&client);
            }
            // A reload drops the angle; also sent when the listener reaches Hyprland again.
            Msg::HyprlandReloaded => {
                if let Some(angle) = self.status.angle {
                    self.apply(angle);
                }
                self.push_status();
            }
            Msg::M575 { file, problem } => {
                let connected = file.is_some();
                self.scroll.m575(file.map(|f| f as _));
                let changed = self.status.m575_connected != Some(connected)
                    || self.status.m575_problem != problem;
                if changed {
                    let state = if connected {
                        "connected"
                    } else {
                        "disconnected"
                    };
                    let why = problem.as_deref().map(|p| format!(": {p}"));
                    eprintln!("poorigator daemon: M575 {state}{}", why.unwrap_or_default());
                    self.status.m575_connected = Some(connected);
                    self.status.m575_problem = problem;
                    self.push_status();
                }
            }
            Msg::M575Input(event) => {
                let (angle, speed) = (self.status.angle.unwrap_or(0), self.config.scroll.speed);
                self.scroll.input(event, angle, speed);
                // Scrolling still counts as mousing, so the layer stays while the ball scrolls.
                if let EventSummary::RelativeAxis(_, axis, value) = event.destructure() {
                    let (dx, dy) = match axis {
                        RelativeAxisCode::REL_X => (value, 0),
                        RelativeAxisCode::REL_Y => (0, value),
                        _ => return,
                    };
                    let layer = self.mouse_layer.motion(Instant::now(), dx, dy);
                    self.set_layer(layer);
                }
            }
            Msg::VoyagerConnected => {
                eprintln!("poorigator daemon: Voyager connected");
                self.status.voyager_connected = Some(true);
                self.regular_at = None;
                if self.config.profiles.mode == ProfileMode::Automatic {
                    self.switch(Profile::VoyagerMount);
                }
                self.push_status();
            }
            Msg::Voyager(event) => self.voyager_event(event),
            Msg::Stop => {} // `run` ends on it before calling this
        }
    }

    fn voyager_event(&mut self, event: HidEvent) {
        match event {
            HidEvent::Key {
                column,
                row,
                pressed,
            } => {
                let key = config::Key { column, row };
                self.mouse_layer.key(Instant::now(), key, pressed);
                if self.config.scroll.key == Some(key) {
                    self.scroll.key(pressed);
                }
                self.broadcast(&Event::Key {
                    column,
                    row,
                    pressed,
                });
            }
            HidEvent::LayerChanged(index) => {
                let layer = self.mouse_layer.layer(Instant::now(), index);
                self.set_layer(layer);
                self.status.layer = Some(index);
                self.broadcast(&Event::Layer { index });
                self.push_status();
            }
            HidEvent::Disconnected => {
                eprintln!("poorigator daemon: Voyager disconnected");
                self.status.voyager_connected = Some(false);
                self.status.layer = None;
                self.mouse_layer.reset(); // nothing goes to a dead link
                self.scroll.key(false); // the scroll key's release will never come
                let profiles = &self.config.profiles;
                if profiles.mode == ProfileMode::Automatic {
                    let delay = Duration::from_millis(profiles.return_delay_ms);
                    self.regular_at = Some(Instant::now() + delay);
                }
                self.push_status();
            }
            _ => {}
        }
    }

    /// One arm per request.
    fn answer(&mut self, client: usize, request: Request) -> Event {
        match request {
            Request::GetStatus => Event::Status(self.status()),
            Request::GetConfig => Event::Config(self.config.clone()),
            Request::SetConfig { section } => self.set_config(section),
            Request::SetAngle {
                degrees,
                preview: true,
            } => {
                self.apply(degrees);
                self.status_reply(client)
            }
            Request::SetAngle {
                degrees,
                preview: false,
            } => self.save_profile(self.status.active_profile, degrees),
            Request::SelectProfile { name } => {
                self.regular_at = None; // a pick by hand holds until the next plug or unplug
                self.select(name);
                self.status_reply(client)
            }
            Request::SaveProfile { name, degrees } => self.save_profile(name, degrees),
        }
    }

    fn set_config(&mut self, section: Section) -> Event {
        let (mut config, key) = (self.config.clone(), self.config.scroll.key);
        let mode = config.profiles.mode;
        config.set(section);
        if let Err(message) = self.save(config) {
            return Event::Error { message };
        }
        match self.config.profiles.mode {
            ProfileMode::Manual => self.regular_at = None, // the current profile stays
            ProfileMode::Automatic if mode == ProfileMode::Manual => {
                let voyager_in = self.status.voyager_connected == Some(true);
                self.switch(if voyager_in {
                    Profile::VoyagerMount
                } else {
                    Profile::Regular
                });
            }
            ProfileMode::Automatic => {}
        }
        (self.mouse_layer).set(Instant::now(), self.config.mouse_layer.clone());
        if self.config.scroll.key != key {
            self.scroll.key(false); // a held old key's release no longer counts
        }
        self.push_status();
        Event::Config(self.config.clone())
    }

    /// `CMD_SET_LAYER [1, layer]`: the firmware's `layer_move` (SPEC S1).
    fn set_layer(&self, layer: Option<u8>) {
        if let (Some(layer), Some(voyager)) = (layer, &self.voyager) {
            voyager.set_layer(true, layer);
        }
    }

    fn save_profile(&mut self, name: Profile, degrees: i32) -> Event {
        let degrees = rotation::wrap(degrees);
        let mut config = self.config.clone();
        config.profiles.set(name, degrees);
        if let Err(message) = self.save(config) {
            return Event::Error { message };
        }
        if name == self.status.active_profile {
            self.apply(degrees);
        }
        self.push_status();
        Event::Config(self.config.clone())
    }

    /// Writes the settings and keeps them.
    fn save(&mut self, config: Config) -> Result<(), String> {
        // Saving now would overwrite the user's broken file.
        if let Some(problem) = &self.status.config_problem {
            return Err(format!(
                "not saved: {problem}. Fix the file, then restart the daemon"
            ));
        }
        config.check()?;
        config::save(&self.config_path, &config)?;
        self.config = config;
        Ok(())
    }

    /// Makes the profile active and applies its saved angle.
    fn select(&mut self, name: Profile) {
        self.status.active_profile = name;
        self.apply(self.config.profiles.get(name));
    }

    /// The automatic profile's switch: nothing is applied when `name` is active already.
    fn switch(&mut self, name: Profile) {
        if self.status.active_profile != name {
            eprintln!("poorigator daemon: automatic profile: {name:?}");
            self.select(name);
        }
    }

    /// Sends the angle to Hyprland and puts the outcome in the status. An unreachable Hyprland is
    /// tried again when the reload listener reaches its event socket.
    fn apply(&mut self, degrees: i32) {
        let degrees = rotation::wrap(degrees);
        self.status.angle = Some(degrees);
        let command = rotation::command(&self.config.m575.hyprland_device, degrees);
        self.status.rotation_problem = match self.hyprland.request(&command) {
            Ok(reply) if reply.trim() == "ok" => None,
            Ok(reply) => Some(format!("Hyprland refused the angle: {}", reply.trim())),
            Err(e) => Some(format!("cannot reach Hyprland: {e}")),
        };
    }

    fn status(&self) -> Status {
        Status {
            profile_mode: self.config.profiles.mode,
            // The hold key is optional: without it the ball alone switches the layer.
            mouse_layer_idle: match self.config.mouse_layer.layer {
                None => Some("the mouse layer is not picked".into()),
                Some(_) => self.waiting_for(),
            },
            scroll_idle: match self.config.scroll.key {
                None => Some("the scroll key is not picked".into()),
                Some(_) => self.scroll_problem.clone().or_else(|| self.waiting_for()),
            },
            ..self.status.clone()
        }
    }

    /// The device the ball features wait for, when one is known to be away. Without it a picked
    /// mouse layer that does nothing looks broken (found on the first run with the real devices).
    fn waiting_for(&self) -> Option<String> {
        if let Some(problem) = &self.status.m575_problem {
            Some(format!("the M575 is {problem}"))
        } else if self.status.m575_connected == Some(false) {
            Some("the M575 is not connected".into())
        } else if self.status.voyager_connected == Some(false) {
            Some("the Voyager is not connected".into())
        } else {
            None
        }
    }

    /// Sends the status to every window. Call it after changing `self.status`.
    fn push_status(&mut self) {
        self.broadcast(&Event::Status(self.status()));
    }

    /// The reply to a request that changed the status, which the other windows get pushed.
    fn status_reply(&mut self, client: usize) -> Event {
        let status = Event::Status(self.status());
        let line = ipc::line(&status);
        self.windows
            .retain(|id, stream| *id == client || write_or_close(stream, &line));
        status
    }

    fn broadcast(&mut self, event: &Event) {
        let line = ipc::line(event);
        self.windows
            .retain(|_, stream| write_or_close(stream, &line));
    }

    fn send(&mut self, client: usize, event: &Event) {
        if let Some(stream) = self.windows.get_mut(&client)
            && !write_or_close(stream, &ipc::line(event))
        {
            self.windows.remove(&client);
        }
    }
}

/// Closes a window that cannot take a line, so its reader thread ends and it can reconnect.
fn write_or_close(stream: &mut UnixStream, line: &str) -> bool {
    let ok = stream.write_all(line.as_bytes()).is_ok();
    if !ok {
        let _ = stream.shutdown(Shutdown::Both);
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::voyager::{Input, fake};
    use crate::scroll::tests::{Did, rel};
    use evdev::RelativeAxisCode as Rel;
    use std::fs;
    use zapp_core::hid::CMD_SET_LAYER;
    use zapp_core::{HidConnection, ZappError};

    struct Fake {
        sent: Vec<String>,
        reply: Result<String, String>,
    }

    impl Hyprland for Fake {
        fn request(&mut self, text: &str) -> Result<String, String> {
            self.sent.push(text.into());
            self.reply.clone()
        }
    }

    /// `regular = 0`, `voyager_mount = 35`; the settings file is written only when a test saves.
    fn core(name: &str, reply: &str) -> Core<Fake> {
        let mut config = Config::default();
        config.profiles.voyager_mount = 35;
        let path = std::env::temp_dir().join(format!(
            "poorigator-core-{}-{name}.toml",
            std::process::id()
        ));
        let fake = Fake {
            sent: vec![],
            reply: Ok(reply.into()),
        };
        Core::new(config, path, None, fake)
    }

    fn turned(core: &Core<Fake>) -> &str {
        core.hyprland.sent.last().expect("a request")
    }

    fn saved(core: &Core<Fake>) -> config::Profiles {
        config::load_or_create(&core.config_path).0.profiles
    }

    #[test]
    fn start_applies_the_regular_angle() {
        let core = core("start", "ok");
        assert_eq!(
            core.hyprland.sent,
            [r#"eval hl.device({ name = "ergo-m575-mouse", rotation = 0 })"#]
        );
        let status = core.status();
        assert_eq!(
            (status.active_profile, status.angle),
            (Profile::Regular, Some(0))
        );
        assert_eq!(status.rotation_problem, None);
    }

    #[test]
    fn select_profile_applies_its_angle_and_makes_it_active() {
        let mut core = core("select", "ok");
        let reply = core.answer(
            0,
            Request::SelectProfile {
                name: Profile::VoyagerMount,
            },
        );
        assert_eq!(turned(&core), rotation::command("ergo-m575-mouse", 35));
        let Event::Status(status) = reply else {
            panic!("{reply:?}")
        };
        assert_eq!(status.active_profile, Profile::VoyagerMount);
        assert_eq!(status.angle, Some(35));
    }

    #[test]
    fn preview_applies_without_saving() {
        let mut core = core("preview", "ok");
        config::save(&core.config_path, &core.config).unwrap();
        core.answer(
            0,
            Request::SelectProfile {
                name: Profile::VoyagerMount,
            },
        );
        core.answer(
            0,
            Request::SetAngle {
                degrees: 40,
                preview: true,
            },
        );
        assert_eq!(turned(&core), rotation::command("ergo-m575-mouse", 40));
        assert_eq!(saved(&core).voyager_mount, 35);
        fs::remove_file(&core.config_path).unwrap();
    }

    #[test]
    fn save_profile_writes_the_file_and_applies_only_the_active_profile() {
        let mut core = core("save", "ok");
        let reply = core.answer(
            0,
            Request::SaveProfile {
                name: Profile::VoyagerMount,
                degrees: 40,
            },
        );
        assert!(matches!(reply, Event::Config(c) if c.profiles.voyager_mount == 40));
        assert_eq!(saved(&core).voyager_mount, 40);
        assert_eq!(
            core.hyprland.sent.len(),
            1,
            "regular is active: nothing new applied"
        );

        core.answer(
            0,
            Request::SaveProfile {
                name: Profile::Regular,
                degrees: -10,
            },
        );
        assert_eq!(saved(&core).regular, 350);
        assert_eq!(turned(&core), rotation::command("ergo-m575-mouse", 350));
        fs::remove_file(&core.config_path).unwrap();
    }

    #[test]
    fn reload_applies_the_current_angle_again() {
        let mut core = core("reload", "ok");
        core.answer(
            0,
            Request::SetAngle {
                degrees: 40,
                preview: true,
            },
        );
        core.handle(Msg::HyprlandReloaded);
        assert_eq!(core.hyprland.sent.len(), 3);
        assert_eq!(turned(&core), rotation::command("ergo-m575-mouse", 40));
    }

    fn automatic(name: &str) -> Core<Fake> {
        let mut core = core(name, "ok");
        core.config.profiles.mode = ProfileMode::Automatic;
        core
    }

    fn unplugged() -> Msg {
        Msg::Voyager(HidEvent::Disconnected)
    }

    const LATER: Duration = Duration::from_secs(3600);

    #[test]
    fn manual_ignores_the_voyager_coming_and_going() {
        let mut core = core("manual", "ok");
        core.handle(Msg::VoyagerConnected);
        core.handle(unplugged());
        assert_eq!(core.tick(Instant::now()), None, "nothing pending");
        core.tick(Instant::now() + LATER);
        assert_eq!(core.hyprland.sent.len(), 1, "only the start's regular");
        assert_eq!(core.status().active_profile, Profile::Regular);
        assert_eq!(core.status().profile_mode, ProfileMode::Manual);
    }

    #[test]
    fn automatic_turns_to_the_voyager_mount_when_the_voyager_connects() {
        let mut core = automatic("auto-plug");
        core.handle(Msg::VoyagerConnected);
        assert_eq!(turned(&core), rotation::command("ergo-m575-mouse", 35));
        let status = core.status();
        assert_eq!(status.active_profile, Profile::VoyagerMount);
        assert_eq!(status.profile_mode, ProfileMode::Automatic);
    }

    #[test]
    fn automatic_turns_back_to_regular_once_the_voyager_is_gone_for_the_delay() {
        let mut core = automatic("auto-unplug");
        core.handle(Msg::VoyagerConnected);
        core.handle(unplugged());
        assert!(
            core.tick(Instant::now()).is_some(),
            "the loop wakes up for it"
        );
        assert_eq!(core.status().active_profile, Profile::VoyagerMount);
        core.tick(Instant::now() + Duration::from_millis(5000));
        assert_eq!(core.status().active_profile, Profile::Regular);
        assert_eq!(turned(&core), rotation::command("ergo-m575-mouse", 0));
    }

    #[test]
    fn a_reconnect_within_the_delay_keeps_the_voyager_mount_and_applies_nothing() {
        let mut core = automatic("auto-replug");
        core.handle(Msg::VoyagerConnected);
        core.handle(unplugged());
        core.handle(Msg::VoyagerConnected);
        core.tick(Instant::now() + LATER);
        assert_eq!(
            core.hyprland.sent.len(),
            2,
            "the start's regular, the mount once"
        );
        assert_eq!(core.status().active_profile, Profile::VoyagerMount);
    }

    #[test]
    fn a_profile_picked_by_hand_in_automatic_holds_until_the_next_plug_or_unplug() {
        let mut core = automatic("auto-hand");
        core.handle(Msg::VoyagerConnected);
        let name = Profile::Regular;
        core.answer(0, Request::SelectProfile { name });
        core.tick(Instant::now() + LATER);
        assert_eq!(core.status().active_profile, Profile::Regular);
        core.handle(unplugged());
        core.handle(Msg::VoyagerConnected);
        assert_eq!(core.status().active_profile, Profile::VoyagerMount);
        // Picked after an unplug: the pending switch to regular does not undo it.
        core.handle(unplugged());
        let name = Profile::VoyagerMount;
        core.answer(0, Request::SelectProfile { name });
        core.tick(Instant::now() + LATER);
        assert_eq!(core.status().active_profile, Profile::VoyagerMount);
    }

    #[test]
    fn switching_to_automatic_applies_the_voyager_rule_and_back_to_manual_keeps_the_profile() {
        let mut core = core("auto-switch", "ok");
        core.handle(Msg::VoyagerConnected);
        let mut profiles = core.config.profiles.clone();
        profiles.mode = ProfileMode::Automatic;
        let section = Section::Profiles(profiles.clone());
        core.answer(0, Request::SetConfig { section });
        assert_eq!(core.status().active_profile, Profile::VoyagerMount);
        assert_eq!(turned(&core), rotation::command("ergo-m575-mouse", 35));

        core.handle(unplugged());
        profiles.mode = ProfileMode::Manual;
        let section = Section::Profiles(profiles);
        core.answer(0, Request::SetConfig { section });
        core.tick(Instant::now() + LATER);
        assert_eq!(core.status().active_profile, Profile::VoyagerMount);
        fs::remove_file(&core.config_path).unwrap();
    }

    #[test]
    fn set_config_refuses_a_device_name_that_breaks_the_lua_string() {
        let mut core = core("bad-name", "ok");
        let m575 = config::M575 {
            hyprland_device: r#"x" }) os.exit() --"#.into(),
            ..Default::default()
        };
        let reply = core.answer(
            0,
            Request::SetConfig {
                section: Section::M575(m575),
            },
        );
        assert!(matches!(reply, Event::Error { .. }), "{reply:?}");
        assert!(!core.config_path.exists());
    }

    #[test]
    fn set_angle_wraps_the_angle() {
        let mut core = core("wrap", "ok");
        let reply = core.answer(
            0,
            Request::SetAngle {
                degrees: 370,
                preview: true,
            },
        );
        assert_eq!(turned(&core), rotation::command("ergo-m575-mouse", 10));
        assert!(matches!(reply, Event::Status(s) if s.angle == Some(10)));
    }

    #[test]
    fn hyprland_error_shows_in_the_status() {
        let mut core = core("error", "error: boom");
        core.answer(
            0,
            Request::SetAngle {
                degrees: 40,
                preview: true,
            },
        );
        let problem = core.status().rotation_problem.expect("a problem");
        assert!(problem.contains("error: boom"), "{problem}");

        core.hyprland.reply = Err("connection refused".into());
        core.handle(Msg::HyprlandReloaded);
        let problem = core.status().rotation_problem.expect("a problem");
        assert!(problem.contains("cannot reach Hyprland"), "{problem}");

        core.hyprland.reply = Ok("ok".into());
        core.handle(Msg::HyprlandReloaded);
        assert_eq!(core.status().rotation_problem, None);
    }

    #[test]
    fn voyager_events_from_a_scripted_link_reach_the_status_and_the_windows() {
        let (tx, rx) = mpsc::channel();
        let (keyboard, _written, link) = fake::voyager();
        let mut link = Some(link);
        let (inputs_tx, inputs) = mpsc::channel();
        thread::spawn(move || {
            voyager::run(inputs, tx, move |_| {
                let link = link.take().ok_or(ZappError::NoKeyboardFound)?;
                Ok(HidConnection::over(link))
            })
        });
        inputs_tx.send(Input::Plugged { pid: 0x1977 }).unwrap();
        keyboard
            .send(fake::report(fake::EVT_FIRMWARE_VERSION, b"abcd/efgh"))
            .unwrap();
        keyboard
            .send(fake::report(fake::EVT_LAYER_CHANGE, &[2]))
            .unwrap();
        keyboard
            .send(fake::report(fake::EVT_KEY_PRESSED, &[3, 1]))
            .unwrap();

        let mut core = core("voyager", "ok");
        let (window, theirs) = UnixStream::pair().unwrap();
        theirs
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        core.handle(Msg::Connected {
            client: 0,
            stream: window,
        });
        // Connected, then the three events.
        for _ in 0..4 {
            let msg = rx.recv_timeout(Duration::from_secs(2));
            core.handle(msg.expect("a message from the Voyager"));
        }

        let status = core.status();
        assert_eq!(status.voyager_connected, Some(true));
        assert_eq!(status.layer, Some(2));
        let mut lines = BufReader::new(theirs).lines();
        let mut seen = Vec::new();
        while !matches!(seen.last(), Some(Event::Key { .. })) {
            let line = lines.next().expect("a line").expect("a line in time");
            seen.push(serde_json::from_str::<Event>(&line).unwrap());
        }
        assert!(seen.contains(&Event::Layer { index: 2 }), "{seen:?}");
        let key = Event::Key {
            column: 3,
            row: 1,
            pressed: true,
        };
        assert_eq!(seen.last(), Some(&key));
    }

    fn ball_x(counts: i32) -> Msg {
        Msg::M575Input(rel(Rel::REL_X, counts))
    }

    #[test]
    fn ball_switches_the_voyager_to_the_mouse_layer_and_back_after_the_delay() {
        const WAIT: Duration = Duration::from_secs(2);
        let (keyboard, written, link) = fake::voyager();
        let mut link = Some(link);
        let (voyager_tx, voyager_msgs) = mpsc::channel();
        let (inputs_tx, inputs) = mpsc::channel();
        thread::spawn(move || {
            voyager::run(inputs, voyager_tx, move |_| {
                let link = link.take().ok_or(ZappError::NoKeyboardFound)?;
                Ok(HidConnection::over(link))
            })
        });
        inputs_tx.send(Input::Plugged { pid: 0x1977 }).unwrap();

        let mut core = core("mouse-layer", "ok");
        core.voyager = Some(voyager::Commands(inputs_tx));
        core.mouse_layer = MouseLayer::new(config::MouseLayer {
            delay_ms: 50,
            layer: Some(3),
            ..Default::default()
        });
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || core.run(rx));
        keyboard
            .send(fake::report(fake::EVT_LAYER_CHANGE, &[0]))
            .unwrap();
        // Connected and layer 0 reach the core before the ball moves.
        for _ in 0..2 {
            tx.send(voyager_msgs.recv_timeout(WAIT).expect("a Voyager message"))
                .unwrap();
        }
        let moved = Instant::now();
        tx.send(ball_x(20)).unwrap();

        let mut set_layer = std::iter::from_fn(|| written.recv_timeout(WAIT).ok())
            .filter(|report| report[0] == CMD_SET_LAYER)
            .map(|report| [report[1], report[2]]);
        assert_eq!(set_layer.next(), Some([1, 3]));
        assert_eq!(set_layer.next(), Some([1, 0]));
        assert!(moved.elapsed() >= Duration::from_millis(50));
    }

    #[test]
    fn a_stop_writes_the_return_layer_before_the_link_closes() {
        const WAIT: Duration = Duration::from_secs(2);
        let (keyboard, written, link) = fake::voyager();
        let mut link = Some(link);
        let (voyager_tx, voyager_msgs) = mpsc::channel();
        let (inputs_tx, inputs) = mpsc::channel();
        thread::spawn(move || {
            voyager::run(inputs, voyager_tx, move |_| {
                let link = link.take().ok_or(ZappError::NoKeyboardFound)?;
                Ok(HidConnection::over(link))
            })
        });
        inputs_tx.send(Input::Plugged { pid: 0x1977 }).unwrap();

        let mut core = core("stop", "ok");
        core.voyager = Some(voyager::Commands(inputs_tx));
        core.mouse_layer = MouseLayer::new(config::MouseLayer {
            delay_ms: 60_000, // the timer never switches back here
            layer: Some(3),
            ..Default::default()
        });
        let (tx, rx) = mpsc::channel();
        let running = thread::spawn(move || core.run(rx));
        keyboard
            .send(fake::report(fake::EVT_LAYER_CHANGE, &[0]))
            .unwrap();
        for _ in 0..2 {
            tx.send(voyager_msgs.recv_timeout(WAIT).expect("a Voyager message"))
                .unwrap();
        }
        tx.send(ball_x(20)).unwrap();
        let set_layer =
            |report: [u8; 32]| (report[0] == CMD_SET_LAYER).then_some([report[1], report[2]]);
        let on = std::iter::from_fn(|| written.recv_timeout(WAIT).ok()).find_map(set_layer);
        assert_eq!(on, Some([1, 3]));

        tx.send(Msg::Stop).unwrap();
        running.join().unwrap();
        // The link is closed once its reader is joined, so everything it wrote is here.
        let rest: Vec<_> = written.try_iter().filter_map(set_layer).collect();
        assert_eq!(rest, [[1, 0]]);
        assert!(
            matches!(written.try_recv(), Err(mpsc::TryRecvError::Disconnected)),
            "the link is closed"
        );
    }

    #[test]
    fn a_voyager_lost_while_the_mouse_layer_is_on_is_sent_nothing_more() {
        let (tx, inputs) = mpsc::channel();
        let mut core = core("mouse-layer-lost", "ok");
        core.voyager = Some(voyager::Commands(tx));
        core.mouse_layer = MouseLayer::new(config::MouseLayer {
            layer: Some(3),
            ..Default::default()
        });
        core.handle(Msg::Voyager(HidEvent::LayerChanged(0)));
        core.handle(ball_x(-20));
        assert!(matches!(inputs.try_recv(), Ok(Input::SetLayer([1, 3]))));

        core.handle(Msg::Voyager(HidEvent::Disconnected));
        assert_eq!(core.mouse_layer.deadline(), None, "no switch back pending");
        core.handle(ball_x(-20));
        assert!(inputs.try_recv().is_err());
    }

    /// The scroll key is column 2, row 1; the scroll devices are fakes logging what they do.
    fn scrolling(name: &str) -> (Core<Fake>, Receiver<Did>) {
        let mut core = core(name, "ok");
        core.config.scroll.key = Some(config::Key { column: 2, row: 1 });
        let (scroll, log) = scroll::tests::fake();
        core.scroll = scroll;
        (core, log)
    }

    fn scroll_key(pressed: bool) -> Msg {
        let (column, row) = (2, 1);
        Msg::Voyager(HidEvent::Key {
            column,
            row,
            pressed,
        })
    }

    fn did(log: &Receiver<Did>) -> Vec<Did> {
        log.try_iter().collect()
    }

    #[test]
    fn the_scroll_key_grabs_the_m575_and_the_ball_scrolls_at_the_angle_in_force() {
        let (mut core, log) = scrolling("scroll");
        let degrees = 90;
        let preview = true;
        core.answer(0, Request::SetAngle { degrees, preview });
        core.handle(scroll_key(true));
        core.handle(ball_x(30)); // turned 90 degrees clockwise: down
        core.handle(scroll_key(false));
        let down = vec![rel(Rel::REL_WHEEL_HI_RES, -120), rel(Rel::REL_WHEEL, -1)];
        let grabbed = [Did::Grab(true), Did::Emit(down), Did::Grab(false)];
        assert_eq!(did(&log), grabbed);
    }

    #[test]
    fn with_the_scroll_key_unset_no_key_grabs_the_m575() {
        let (mut core, log) = scrolling("scroll-unset");
        core.config.scroll.key = None;
        core.handle(scroll_key(true));
        core.handle(ball_x(30));
        assert_eq!(did(&log), []);
        let idle = core.status().scroll_idle;
        assert_eq!(idle.as_deref(), Some("the scroll key is not picked"));
    }

    #[test]
    fn the_m575_is_released_when_the_voyager_goes_away_with_the_key_held() {
        let (mut core, log) = scrolling("scroll-voyager-lost");
        core.handle(scroll_key(true));
        core.handle(Msg::Voyager(HidEvent::Disconnected));
        assert_eq!(did(&log), [Did::Grab(true), Did::Grab(false)]);
    }

    #[test]
    fn the_m575_is_released_when_the_core_loop_ends() {
        let (mut core, log) = scrolling("scroll-exit");
        core.handle(scroll_key(true));
        let (tx, rx) = mpsc::channel();
        drop(tx); // every sender gone: the loop ends and the core is dropped
        core.run(rx);
        assert_eq!(did(&log), [Did::Grab(true), Did::Grab(false)]);
    }

    #[test]
    fn changing_the_scroll_key_while_it_is_held_releases_the_m575() {
        let (mut core, log) = scrolling("scroll-new-key");
        core.handle(scroll_key(true));
        let key = Some(config::Key { column: 4, row: 0 });
        let section = Section::Scroll(config::Scroll { key, speed: 1.0 });
        core.answer(0, Request::SetConfig { section });
        assert_eq!(did(&log), [Did::Grab(true), Did::Grab(false)]);
        fs::remove_file(&core.config_path).unwrap();
    }

    #[test]
    fn a_picked_feature_says_which_device_it_waits_for() {
        let (mut core, _log) = scrolling("waiting-for");
        core.config.mouse_layer.layer = Some(4);
        assert_eq!(core.status().mouse_layer_idle, None); // devices not watched: nothing known
        core.status.m575_connected = Some(true);
        core.status.voyager_connected = Some(false);
        let idle = Some("the Voyager is not connected");
        assert_eq!(core.status().mouse_layer_idle.as_deref(), idle);
        assert_eq!(core.status().scroll_idle.as_deref(), idle);
        core.handle(Msg::M575 {
            file: None,
            problem: Some("found but not readable (udev rule installed?)".into()),
        });
        let idle = Some("the M575 is found but not readable (udev rule installed?)");
        assert_eq!(core.status().mouse_layer_idle.as_deref(), idle);
        assert_eq!(core.status().scroll_idle.as_deref(), idle);
        core.handle(Msg::M575 {
            file: None,
            problem: None,
        });
        let idle = Some("the M575 is not connected");
        assert_eq!(core.status().mouse_layer_idle.as_deref(), idle);
    }

    #[test]
    fn scrolling_still_switches_the_mouse_layer() {
        let (mut core, _log) = scrolling("scroll-mouse-layer");
        let (tx, inputs) = mpsc::channel();
        core.voyager = Some(voyager::Commands(tx));
        core.mouse_layer = MouseLayer::new(config::MouseLayer {
            layer: Some(3),
            ..Default::default()
        });
        core.handle(Msg::Voyager(HidEvent::LayerChanged(0)));
        core.handle(scroll_key(true));
        core.handle(ball_x(20));
        assert!(matches!(inputs.try_recv(), Ok(Input::SetLayer([1, 3]))));
    }
}
