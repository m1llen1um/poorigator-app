//! The window: a Tauri web view showing the page in `ui/`. It never opens a device: everything
//! goes through the daemon's socket.
//!
//! The Rust side owns the connection. A background thread keeps it up and keeps the last status
//! and settings for a page that has just loaded (the `state` command). Every daemon event goes to
//! the page as a Tauri event named after its `type` (`status`, `config`, `key`, `layer`,
//! `error`), and `state` (the whole `Snapshot`) when the connection comes or goes. The page sends
//! any `ipc::Request` with the `send` command; the replies come back as events.

use std::env;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use serde::Serialize;
use serde_json::Value;
use tauri::{Emitter, WebviewUrl, WebviewWindowBuilder};

use crate::config::Config;
use crate::ipc::{self, Event, Request, Status, Writer};

pub const NOT_RUNNING: &str =
    "The daemon is not running. Start it with: systemctl --user start poorigator";

const CONNECTING: &str = "Connecting to the daemon...";

/// How long the background thread waits between connection attempts.
const RETRY: Duration = Duration::from_secs(1);

/// Opens the window and returns when it is closed.
pub fn run() -> Result<(), String> {
    let socket = ipc::socket_path()?;
    // Without a display tao panics; v0.1 printed this instead.
    let no_display = ["WAYLAND_DISPLAY", "DISPLAY"]
        .iter()
        .all(|name| env::var_os(name).is_none_or(|value| value.is_empty()));
    if no_display {
        return Err(
            "no display to open the window on: WAYLAND_DISPLAY and DISPLAY are not set".into(),
        );
    }
    let link = Arc::new(Link::default());
    tauri::Builder::default()
        .manage(link.clone())
        .invoke_handler(tauri::generate_handler![state, send, start_tab])
        .setup(move |app| {
            WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("poorigator")
                .build()?;
            let handle = app.handle().clone();
            thread::spawn(move || {
                keep_connected(&socket, &link, &|name, payload| {
                    let _ = handle.emit(name, payload);
                })
            });
            Ok(())
        })
        .run(tauri::generate_context!())
        .map_err(|e| e.to_string())
}

/// What a page that has just loaded shows; events keep it current from then on.
#[tauri::command]
fn state(link: tauri::State<Arc<Link>>) -> Snapshot {
    link.snapshot()
}

/// Sends any request as the socket carries it, such as
/// `{"type":"set_config","section":{"appearance":{"theme":"light"}}}`.
#[tauri::command]
fn send(link: tauri::State<Arc<Link>>, request: Request) -> Result<(), String> {
    link.send(&request)
}

/// The tab to open on, from `POORIGATOR_TAB` (`rotation`, `mouse-layer`, `scroll`, `settings`),
/// so a screenshot needs no click.
#[tauri::command]
fn start_tab() -> Option<String> {
    env::var("POORIGATOR_TAB").ok()
}

/// The connection, shared by the commands and the background thread.
pub struct Link(Mutex<Inner>);

struct Inner {
    writer: Option<Writer>,
    snapshot: Snapshot,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Snapshot {
    /// What to show instead of the daemon's state; `None` while connected.
    pub banner: Option<String>,
    /// The daemon's last status; `None` while not connected.
    pub status: Option<Status>,
    /// The daemon's settings; `None` while not connected.
    pub config: Option<Config>,
}

impl Default for Link {
    fn default() -> Link {
        Link(Mutex::new(Inner {
            writer: None,
            snapshot: Snapshot {
                banner: Some(CONNECTING.into()),
                status: None,
                config: None,
            },
        }))
    }
}

impl Link {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0
            .lock()
            .expect("no code panics while holding the link")
    }

    pub fn snapshot(&self) -> Snapshot {
        self.lock().snapshot.clone()
    }

    /// Fails while not connected (the banner says so).
    pub fn send(&self, request: &Request) -> Result<(), String> {
        let mut inner = self.lock();
        let writer = inner.writer.as_mut().ok_or("not connected to the daemon")?;
        writer.send(request).map_err(|e| e.to_string())
    }

    /// Keeps the snapshot current; returns the page events for one daemon event.
    fn apply(&self, event: Event) -> Vec<(String, Value)> {
        let mut events = vec![page_event(&event)];
        let snapshot = &mut self.lock().snapshot;
        match event {
            Event::Status(status) => snapshot.status = Some(status),
            Event::Config(config) => snapshot.config = Some(config),
            // The status line follows the layer whether the daemon pushes `layer`, `status`, or both.
            Event::Layer { index } => {
                if let Some(status) = &mut snapshot.status {
                    status.layer = Some(index);
                    events.push(page_event(&Event::Status(status.clone())));
                }
            }
            _ => {}
        }
        events
    }

    /// Starts over with a new connection, or none; tells the page (the `state` event) when the
    /// banner changes. While retrying every second it stays the same.
    fn reset(&self, writer: Option<Writer>, banner: Option<String>, emit: &dyn Fn(&str, Value)) {
        let mut inner = self.lock();
        inner.writer = writer;
        let changed = inner.snapshot.banner != banner;
        inner.snapshot = Snapshot {
            banner,
            status: None,
            config: None,
        };
        let snapshot = serde_json::to_value(&inner.snapshot).expect("the snapshot always encodes");
        drop(inner);
        if changed {
            emit("state", snapshot);
        }
    }
}

/// A daemon event as the page hears it: named after its `type`, the other fields as the payload.
fn page_event(event: &Event) -> (String, Value) {
    let mut payload = serde_json::to_value(event).expect("protocol types always encode");
    let name = payload
        .as_object_mut()
        .and_then(|fields| fields.remove("type"))
        .and_then(|name| name.as_str().map(String::from))
        .expect("every event has a type");
    (name, payload)
}

/// Runs until the program ends.
fn keep_connected(socket: &Path, link: &Link, emit: &dyn Fn(&str, Value)) {
    loop {
        let e = connection(socket, link, emit).unwrap_err();
        let problem = match e.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => NOT_RUNNING.to_string(),
            _ => e.to_string(),
        };
        link.reset(None, Some(problem), emit);
        thread::sleep(RETRY);
    }
}

/// One connection, until it fails.
fn connection(socket: &Path, link: &Link, emit: &dyn Fn(&str, Value)) -> io::Result<()> {
    let (mut writer, mut reader) = ipc::connect(socket)?;
    writer.send(&Request::GetStatus)?;
    writer.send(&Request::GetConfig)?;
    link.reset(Some(writer), None, emit);
    loop {
        for (name, payload) in link.apply(reader.recv()?) {
            emit(&name, payload);
        }
    }
}

#[cfg(test)]
mod tests;
