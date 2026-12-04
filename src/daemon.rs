//! The background part. One core thread owns all state and reads one channel; every other thread
//! (socket clients, the Hyprland reload listener, the devices later) only sends `Msg`s into it.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use crate::config::{self, Config, Section};
use crate::ipc::{self, Event, Profile, Request, Status};
use crate::rotation::{self, Hyprland};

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
    Connected { client: usize, stream: UnixStream },
    Request { client: usize, request: Request },
    BadLine { client: usize, error: String },
    Disconnected { client: usize },
    HyprlandReloaded,
}

/// Runs until killed. Fails when another daemon answers on the socket.
pub fn run(paths: &Paths) -> Result<(), String> {
    let listener = bind(&paths.socket)?;
    eprintln!("poorigator daemon: listening on {}", paths.socket.display());
    let (config, problem) = config::load_or_create(&paths.config);
    if let Some(problem) = &problem {
        eprintln!("poorigator daemon: {problem}");
    }
    let (tx, rx) = mpsc::channel();
    if let Some(dir) = paths.hyprland.clone() {
        let tx = tx.clone();
        thread::spawn(move || {
            rotation::watch_reloads(&dir, || tx.send(Msg::HyprlandReloaded).is_ok())
        });
    }
    thread::spawn(move || accept(listener, tx));
    let hyprland = rotation::Socket(paths.hyprland.clone());
    Core::new(config, paths.config.clone(), problem, hyprland).run(rx);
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
}

impl<H: Hyprland> Core<H> {
    /// Applies the "regular" angle: every start is "regular" (F2).
    fn new(config: Config, config_path: PathBuf, problem: Option<String>, hyprland: H) -> Self {
        let mut core = Core {
            config,
            config_path,
            status: Status {
                config_problem: problem,
                ..Status::default()
            },
            windows: HashMap::new(),
            hyprland,
        };
        core.apply(core.config.profiles.regular);
        core
    }

    fn run(mut self, rx: Receiver<Msg>) {
        for msg in rx {
            self.handle(msg);
        }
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
                let reply = self.answer(client, request);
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
                self.status.active_profile = name;
                self.apply(self.config.profiles.get(name));
                self.status_reply(client)
            }
            Request::SaveProfile { name, degrees } => self.save_profile(name, degrees),
        }
    }

    fn set_config(&mut self, section: Section) -> Event {
        let mut config = self.config.clone();
        config.set(section);
        if let Err(message) = self.save(config) {
            return Event::Error { message };
        }
        self.push_status();
        Event::Config(self.config.clone())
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
        let mouse_layer = &self.config.mouse_layer;
        let unset = mouse_layer.layer.is_none() || mouse_layer.key.is_none();
        Status {
            mouse_layer_idle: unset.then(|| "the mouse layer or its key is not picked".into()),
            scroll_idle: self
                .config
                .scroll
                .key
                .is_none()
                .then(|| "the scroll key is not picked".into()),
            ..self.status.clone()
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
    use std::fs;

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
}
