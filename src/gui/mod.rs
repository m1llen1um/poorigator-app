//! The window. It never opens a device: everything goes through the daemon's socket.
//!
//! `Link` is the plain-Rust state behind the drawing (connection, last status, banner); a
//! background thread keeps it connected. Each tab lives in its own file and gets `&mut Link`.

mod layout;
mod mouse_layer;
mod rotation;
mod scroll;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use eframe::egui;

use crate::config::{Config, Key};
use crate::ipc::{self, Event, Profile, Request, Status, Writer};

pub const NOT_RUNNING: &str =
    "The daemon is not running. Start it with: systemctl --user start poorigator";

/// How long the background thread waits between connection attempts.
const RETRY: Duration = Duration::from_secs(1);

/// Opens the window and returns when it is closed.
pub fn run() -> Result<(), String> {
    let socket = ipc::socket_path()?;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("poorigator")
            .with_app_id("poorigator"),
        ..Default::default()
    };
    eframe::run_native(
        "poorigator",
        options,
        Box::new(|cc| {
            let ctx = cc.egui_ctx.clone();
            Ok(Box::new(App {
                link: Link::start(socket, move || ctx.request_repaint()),
                tab: Tab::Rotation,
                layout: layout::State::default(),
            }))
        }),
    )
    .map_err(|e| e.to_string())
}

/// The window's view of the daemon.
pub struct Link {
    updates: Receiver<Update>,
    writer: Option<Writer>,
    problem: Option<String>,
    /// The daemon's last status; `None` while not connected.
    pub status: Option<Status>,
    /// The daemon's settings; `None` while not connected.
    pub config: Option<Config>,
    /// Voyager keys held down now, from `key` events.
    pub pressed: Vec<Key>,
}

enum Update {
    Up(Writer),
    Down(String),
    Event(Event),
}

impl Link {
    /// Connects in the background and keeps reconnecting. `wake` runs after every update, so the
    /// window can repaint.
    pub fn start(socket: PathBuf, wake: impl Fn() + Send + 'static) -> Link {
        let (tx, updates) = mpsc::channel();
        thread::spawn(move || keep_connected(&socket, &tx, &wake));
        Link {
            updates,
            writer: None,
            problem: None,
            status: None,
            config: None,
            pressed: Vec::new(),
        }
    }

    /// Applies what the background thread received. Called once per frame.
    pub fn poll(&mut self) {
        while let Ok(update) = self.updates.try_recv() {
            match update {
                Update::Up(writer) => {
                    self.writer = Some(writer);
                    self.problem = None;
                }
                Update::Down(problem) => {
                    self.writer = None;
                    self.problem = Some(problem);
                    self.status = None;
                    self.config = None;
                    self.pressed.clear();
                }
                Update::Event(Event::Status(status)) => self.status = Some(status),
                Update::Event(Event::Config(config)) => self.config = Some(config),
                Update::Event(Event::Layer { index }) => {
                    if let Some(status) = &mut self.status {
                        status.layer = Some(index);
                    }
                }
                Update::Event(Event::Key {
                    column,
                    row,
                    pressed,
                }) => {
                    let key = Key { column, row };
                    self.pressed.retain(|k| *k != key);
                    if pressed {
                        self.pressed.push(key);
                    }
                }
                Update::Event(_) => {}
            }
        }
    }

    /// What to show instead of the daemon's state; `None` while connected.
    pub fn banner(&self) -> Option<&str> {
        match (&self.writer, &self.problem) {
            (Some(_), _) => None,
            (None, Some(problem)) => Some(problem),
            (None, None) => Some("Connecting to the daemon..."),
        }
    }

    /// Sends a request; dropped while not connected (the banner says so). Replies arrive through
    /// `poll`.
    pub fn send(&mut self, request: &Request) {
        if let Some(writer) = &mut self.writer
            && writer.send(request).is_err()
        {
            self.writer = None;
        }
    }
}

/// Runs until the window is gone.
fn keep_connected(socket: &Path, tx: &Sender<Update>, wake: &dyn Fn()) {
    let send = |update| {
        let _ = tx.send(update);
        wake();
    };
    loop {
        let e = connection(socket, &send).unwrap_err();
        let problem = match e.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => NOT_RUNNING.to_string(),
            _ => e.to_string(),
        };
        if tx.send(Update::Down(problem)).is_err() {
            return;
        }
        wake();
        thread::sleep(RETRY);
    }
}

/// One connection, until it fails.
fn connection(socket: &Path, send: &dyn Fn(Update)) -> io::Result<()> {
    let (mut writer, mut reader) = ipc::connect(socket)?;
    writer.send(&Request::GetStatus)?;
    writer.send(&Request::GetConfig)?;
    send(Update::Up(writer));
    loop {
        send(Update::Event(reader.recv()?));
    }
}

/// The status bar's four fields.
pub fn status_bar(status: Option<&Status>) -> [String; 4] {
    let device = |connected: Option<bool>| match connected {
        Some(true) => "connected",
        Some(false) => "not connected",
        None => "unknown",
    };
    let profile = match status.map(|s| s.active_profile) {
        Some(Profile::Regular) => "regular",
        Some(Profile::VoyagerMount) => "Voyager mount",
        None => "unknown",
    };
    let layer = status
        .and_then(|s| s.layer)
        .map_or("unknown".to_string(), |l| l.to_string());
    // The daemon's reason (found but not readable) says more than "not connected".
    let m575 = status
        .and_then(|s| s.m575_problem.as_deref())
        .unwrap_or_else(|| device(status.and_then(|s| s.m575_connected)));
    [
        format!("M575: {m575}"),
        format!(
            "Voyager: {}",
            device(status.and_then(|s| s.voyager_connected))
        ),
        format!("Profile: {profile}"),
        format!("Layer: {layer}"),
    ]
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Rotation,
    MouseLayer,
    Scroll,
    Layout,
}

struct App {
    link: Link,
    tab: Tab,
    layout: layout::State,
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.link.poll();
        egui::Panel::top("tabs").show(ui, |ui| {
            let warn = ui.visuals().warn_fg_color;
            if let Some(banner) = self.link.banner() {
                ui.colored_label(warn, banner);
            }
            let config_problem = self
                .link
                .status
                .as_ref()
                .and_then(|s| s.config_problem.as_ref());
            if let Some(problem) = config_problem {
                ui.colored_label(warn, format!("Settings file: {problem}"));
            }
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Rotation, "Rotation");
                ui.selectable_value(&mut self.tab, Tab::MouseLayer, "Mouse layer");
                ui.selectable_value(&mut self.tab, Tab::Scroll, "Scroll");
                ui.selectable_value(&mut self.tab, Tab::Layout, "Layout");
            });
        });
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                for field in status_bar(self.link.status.as_ref()) {
                    ui.label(field);
                    ui.separator();
                }
            });
        });
        egui::CentralPanel::default().show(ui, |ui| match self.tab {
            Tab::Rotation => rotation::show(ui, &mut self.link),
            Tab::MouseLayer => mouse_layer::show(ui, &mut self.link),
            Tab::Scroll => scroll::show(ui, &mut self.link),
            Tab::Layout => layout::show(ui, &mut self.link, &mut self.layout),
        });
    }
}

#[cfg(test)]
mod tests;
