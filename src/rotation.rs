//! The M575's angle through Hyprland (spike S2): the command, the request socket and the reload
//! listener. Hyprland keeps the angle by device name, so a reconnecting M575 needs nothing; only a
//! config reload drops it.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, thread};

/// How long Hyprland may take to answer, and the wait between tries to reach its event socket.
const TIMEOUT: Duration = Duration::from_secs(2);

/// Any whole angle as 0-359: 370 is 10, -10 is 350.
pub fn wrap(degrees: i32) -> i32 {
    degrees.rem_euclid(360)
}

/// The request that turns `device`. `Config::check` keeps `"`, `\` and newlines out of the name.
pub fn command(device: &str, degrees: i32) -> String {
    format!(r#"eval hl.device({{ name = "{device}", rotation = {degrees} }})"#)
}

/// `$XDG_RUNTIME_DIR/hypr/$HYPRLAND_INSTANCE_SIGNATURE`, `None` outside a Hyprland session.
pub fn hyprland_dir() -> Option<PathBuf> {
    let runtime = env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty())?;
    let instance = env::var_os("HYPRLAND_INSTANCE_SIGNATURE").filter(|v| !v.is_empty())?;
    Some(PathBuf::from(runtime).join("hypr").join(instance))
}

/// Sends one request to Hyprland. Tests use a fake.
pub trait Hyprland {
    /// The reply text, or `Err` when Hyprland cannot be reached.
    fn request(&mut self, text: &str) -> Result<String, String>;
}

/// The request socket `.socket.sock` in this folder (`hyprland_dir`), one connection per request.
pub struct Socket(pub Option<PathBuf>);

impl Hyprland for Socket {
    fn request(&mut self, text: &str) -> Result<String, String> {
        let dir = self
            .0
            .as_deref()
            .ok_or("not in a Hyprland session (HYPRLAND_INSTANCE_SIGNATURE is not set)")?;
        let path = dir.join(".socket.sock");
        talk(&path, text).map_err(|e| format!("{}: {e}", path.display()))
    }
}

fn talk(path: &Path, text: &str) -> io::Result<String> {
    let mut stream = UnixStream::connect(path)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    stream.write_all(text.as_bytes())?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply)?;
    Ok(reply)
}

/// Calls `reloaded` on every Hyprland config reload (the event line `configreloaded>>`) and on
/// every connect to the event socket `.socket2.sock`, since a reload while away went unseen.
/// Reconnects forever; returns when `reloaded` returns false.
pub fn watch_reloads(dir: &Path, mut reloaded: impl FnMut() -> bool) {
    loop {
        if let Ok(stream) = UnixStream::connect(dir.join(".socket2.sock")) {
            if !reloaded() {
                return;
            }
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                if line == "configreloaded>>" && !reloaded() {
                    return;
                }
            }
        }
        thread::sleep(TIMEOUT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::net::UnixListener;
    use std::sync::mpsc;

    fn temp(name: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("poorigator-rot-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn angles_wrap_into_0_to_359() {
        assert_eq!([370, -10, 0, 359, 720].map(wrap), [10, 350, 0, 359, 0]);
    }

    #[test]
    fn socket_sends_the_request_and_returns_the_reply() {
        let dir = temp("request");
        let listener = UnixListener::bind(dir.join(".socket.sock")).unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0; 256];
            let n = stream.read(&mut buf).unwrap();
            stream.write_all(b"ok").unwrap();
            String::from_utf8(buf[..n].to_vec()).unwrap()
        });
        let mut socket = Socket(Some(dir.clone()));
        assert_eq!(socket.request("eval x"), Ok("ok".into()));
        assert_eq!(server.join().unwrap(), "eval x");
        // Nobody listens any more.
        assert!(socket.request("eval x").is_err());
        assert!(Socket(None).request("eval x").is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn connect_and_reload_line_count_as_reloads() {
        let dir = temp("events");
        let listener = UnixListener::bind(dir.join(".socket2.sock")).unwrap();
        let (tx, rx) = mpsc::channel();
        let watcher = thread::spawn({
            let dir = dir.clone();
            move || watch_reloads(&dir, || tx.send(()).is_ok())
        });
        let (mut events, _) = listener.accept().unwrap();
        let wait = Duration::from_secs(5);
        rx.recv_timeout(wait).expect("connect counts");
        events.write_all(b"workspace>>2\n").unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
        events.write_all(b"configreloaded>>\n").unwrap();
        rx.recv_timeout(wait).expect("reload counts");
        drop(rx);
        events.write_all(b"configreloaded>>\n").unwrap();
        watcher.join().unwrap();
        fs::remove_dir_all(dir).unwrap();
    }
}
