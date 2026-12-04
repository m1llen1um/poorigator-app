//! The background part. One core thread owns all state and reads one channel; every other thread
//! (socket clients now, the devices and the Hyprland listener later) only sends `Msg`s into it.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use crate::config::{self, Config, Section};
use crate::ipc::{self, Event, Request, Status};

/// Where the daemon keeps its files. Tests point these at a temporary folder.
pub struct Paths {
    pub config: PathBuf,
    pub socket: PathBuf,
}

impl Paths {
    pub fn from_env() -> Result<Paths, String> {
        Ok(Paths {
            config: config::path()?,
            socket: ipc::socket_path()?,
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
    thread::spawn(move || accept(listener, tx));
    Core {
        config,
        config_path: paths.config.clone(),
        status: Status {
            config_problem: problem,
            ..Status::default()
        },
        windows: HashMap::new(),
    }
    .run(rx);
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

struct Core {
    config: Config,
    config_path: PathBuf,
    /// The pushed status, except the fields `status()` derives from the settings.
    status: Status,
    windows: HashMap<usize, UnixStream>,
}

impl Core {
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
                let reply = self.answer(request);
                self.send(client, &reply);
            }
            Msg::BadLine { client, error } => {
                let message = format!("bad request: {error}");
                self.send(client, &Event::Error { message });
            }
            Msg::Disconnected { client } => {
                self.windows.remove(&client);
            }
        }
    }

    /// One arm per request. A card that implements a request replaces its `NotImplemented`.
    fn answer(&mut self, request: Request) -> Event {
        match request {
            Request::GetStatus => Event::Status(self.status()),
            Request::GetConfig => Event::Config(self.config.clone()),
            Request::SetConfig { section } => self.set_config(section),
            Request::SetAngle { .. }
            | Request::SelectProfile { .. }
            | Request::SaveProfile { .. } => Event::NotImplemented,
        }
    }

    fn set_config(&mut self, section: Section) -> Event {
        // Saving now would overwrite the user's broken file.
        if let Some(problem) = &self.status.config_problem {
            let message = format!("not saved: {problem}. Fix the file, then restart the daemon");
            return Event::Error { message };
        }
        let mut config = self.config.clone();
        config.set(section);
        if let Err(message) = config::save(&self.config_path, &config) {
            return Event::Error { message };
        }
        self.config = config;
        self.push_status();
        Event::Config(self.config.clone())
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
