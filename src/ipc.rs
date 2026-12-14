//! The socket protocol between the window and the daemon, and a small blocking client.
//!
//! `$XDG_RUNTIME_DIR/poorigator.sock`, one JSON object per line, tagged by `type`. The daemon's
//! first line on every connection is `hello` with the protocol version. Then the window sends
//! requests and gets one reply each, in order; pushed events (`status`, `key`, `layer`) can come
//! in between.
//!
//! ```text
//! <- {"type":"hello","version":2}
//! -> {"type":"get_status"}
//! <- {"type":"status","m575_connected":null,...,"active_profile":"regular",...}
//! -> {"type":"set_config","section":{"scroll":{"speed":1.5}}}
//! <- {"type":"config","m575":{...},"profiles":{...},"mouse_layer":{...},"scroll":{...}}
//! ```

use std::env;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::{Config, ProfileMode, Section};

/// Bump on any change that an older window or daemon would misread.
pub const PROTOCOL_VERSION: u32 = 2;

/// `$XDG_RUNTIME_DIR/poorigator.sock`.
pub fn socket_path() -> Result<PathBuf, String> {
    let dir = env::var_os("XDG_RUNTIME_DIR")
        .filter(|dir| !dir.is_empty())
        .ok_or("XDG_RUNTIME_DIR is not set")?;
    Ok(PathBuf::from(dir).join("poorigator.sock"))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Profile {
    #[default]
    Regular,
    VoyagerMount,
}

/// Window to daemon.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    /// Replied with `status`.
    GetStatus,
    /// Replied with `config`.
    GetConfig,
    /// Replaces one whole section and saves the file. Replied with `config`, which also goes
    /// to every other window, and `status` is pushed to every window.
    SetConfig { section: Section },
    /// Applies the angle (wrapped into 0-359). `preview: true` (dragging the dial) saves nothing
    /// and is replied with `status`, which is pushed to the other windows. `false` is
    /// `save_profile` for the active profile, replied like it.
    SetAngle { degrees: i32, preview: bool },
    /// Applies the profile's saved angle and makes it active. Replied like `set_angle`.
    SelectProfile { name: Profile },
    /// Saves the angle (wrapped) into the profile, and applies it when that profile is active.
    /// Replied with `config`, which also goes to every other window, and `status` is pushed to
    /// every window.
    SaveProfile { name: Profile, degrees: i32 },
}

/// Daemon to window: replies and pushed events.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// The first line on every connection.
    Hello { version: u32 },
    /// Reply to `get_status`, and pushed to every window when the status changes.
    Status(Status),
    /// Reply to `get_config` and `set_config`.
    Config(Config),
    /// Pushed: a Voyager key went down or up.
    Key { column: u8, row: u8, pressed: bool },
    /// Pushed: the Voyager's active layer changed.
    Layer { index: u8 },
    /// Reply to a request that failed or could not be read.
    Error { message: String },
}

/// Fields without data yet are `null`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub m575_connected: Option<bool>,
    /// Why a found M575 is not open, such as "found but not readable (udev rule installed?)".
    /// `null` when it is open or not found.
    pub m575_problem: Option<String>,
    pub voyager_connected: Option<bool>,
    /// Never saved: every start is "regular".
    pub active_profile: Profile,
    /// From the settings: in Automatic the Voyager picks `active_profile`.
    pub profile_mode: ProfileMode,
    /// The M575's current angle, 0-359. `rotation_problem` says whether Hyprland took it.
    pub angle: Option<i32>,
    /// Why Hyprland did not take the angle, `null` when it answered `ok`. `ok` does not mean the
    /// M575 is connected: Hyprland keeps the angle by name until it appears.
    pub rotation_problem: Option<String>,
    /// The Voyager's active layer.
    pub layer: Option<u8>,
    /// Why the settings file is not used, `null` when it is fine.
    pub config_problem: Option<String>,
    /// Why the mouse layer stays idle, `null` when it is ready.
    pub mouse_layer_idle: Option<String>,
    /// Why ball scrolling stays idle, `null` when it is ready.
    pub scroll_idle: Option<String>,
}

/// One message as a line on the socket.
pub fn line<T: Serialize>(message: &T) -> String {
    let mut line = serde_json::to_string(message).expect("protocol types always encode");
    line.push('\n');
    line
}

/// Connects to the daemon and checks its protocol version. The two halves can live on different
/// threads: a window sends from its UI thread and reads events on another.
pub fn connect(path: &Path) -> io::Result<(Writer, Reader)> {
    let stream = UnixStream::connect(path)?;
    let mut reader = Reader(BufReader::new(stream.try_clone()?));
    match reader.recv()? {
        Event::Hello { version } if version == PROTOCOL_VERSION => Ok((Writer(stream), reader)),
        Event::Hello { version } => Err(io::Error::other(format!(
            "the daemon speaks protocol {version}, this program {PROTOCOL_VERSION}: restart the daemon"
        ))),
        other => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("expected hello from the daemon, got {other:?}"),
        )),
    }
}

pub struct Writer(UnixStream);

impl Writer {
    pub fn send(&mut self, request: &Request) -> io::Result<()> {
        self.0.write_all(line(request).as_bytes())
    }
}

pub struct Reader(BufReader<UnixStream>);

impl Reader {
    /// Blocks until the next line. The daemon closing the connection is `UnexpectedEof`.
    pub fn recv(&mut self) -> io::Result<Event> {
        let mut line = String::new();
        if self.0.read_line(&mut line)? == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the daemon closed the connection",
            ));
        }
        serde_json::from_str(&line).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }
}
