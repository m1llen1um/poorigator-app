//! The window's Rust side against a fake daemon on a temporary socket. Not the real daemon code:
//! it opens devices and Hyprland unless told otherwise through the environment.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::{Link, NOT_RUNNING, keep_connected};
use crate::config::{Appearance, Config, Section, Theme};
use crate::ipc::{self, Event, Profile, Request, Status};

/// A temporary folder, removed on drop.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let dir =
            std::env::temp_dir().join(format!("poorigator-gui-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Folder(dir)
    }
    fn socket(&self) -> PathBuf {
        self.0.join("poorigator.sock")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The window's Rust side; `page` gets every event the page would.
struct Window {
    link: Arc<Link>,
    page: Receiver<(String, Value)>,
}

impl Window {
    fn start(folder: &Folder) -> Window {
        let (socket, link) = (folder.socket(), Arc::new(Link::default()));
        let (tx, page) = mpsc::channel();
        let shared = link.clone();
        thread::spawn(move || {
            keep_connected(&socket, &shared, &|name, payload| {
                let _ = tx.send((name.to_string(), payload));
            })
        });
        Window { link, page }
    }
    fn next(&self) -> (String, Value) {
        self.page
            .recv_timeout(Duration::from_secs(5))
            .expect("a page event")
    }
}

/// A fake daemon with one window connected: it said hello and got `get_status`, `get_config`.
struct Fake {
    stream: UnixStream,
    requests: BufReader<UnixStream>,
    _listener: UnixListener,
}

impl Fake {
    fn accept(listener: UnixListener) -> Fake {
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
                Err(e) => panic!("the window never connected: {e}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut fake = Fake {
            requests: BufReader::new(stream.try_clone().unwrap()),
            stream,
            _listener: listener,
        };
        fake.push(&Event::Hello {
            version: ipc::PROTOCOL_VERSION,
        });
        assert_eq!(fake.request(), Request::GetStatus);
        assert_eq!(fake.request(), Request::GetConfig);
        fake
    }
    fn push(&mut self, event: &Event) {
        self.stream.write_all(ipc::line(event).as_bytes()).unwrap();
    }
    fn request(&mut self) -> Request {
        let mut line = String::new();
        self.requests.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }
}

fn state(banner: Option<&str>) -> (String, Value) {
    let snapshot = json!({ "banner": banner, "status": null, "config": null });
    ("state".to_string(), snapshot)
}

fn connected(name: &str) -> (Folder, Window, Fake) {
    let folder = Folder::new(name);
    let listener = UnixListener::bind(folder.socket()).unwrap();
    let window = Window::start(&folder);
    let daemon = Fake::accept(listener);
    assert_eq!(window.next(), state(None));
    (folder, window, daemon)
}

#[test]
fn shows_the_banner_without_a_daemon_and_hides_it_once_the_daemon_starts() {
    let folder = Folder::new("start");
    let window = Window::start(&folder);
    assert_eq!(window.next(), state(Some(NOT_RUNNING)));
    assert!(NOT_RUNNING.contains("systemctl --user start poorigator"));
    assert_eq!(window.link.snapshot().banner.as_deref(), Some(NOT_RUNNING));
    assert!(window.link.send(&Request::GetStatus).is_err());

    let mut daemon = Fake::accept(UnixListener::bind(folder.socket()).unwrap());
    assert_eq!(window.next(), state(None));
    daemon.push(&Event::Status(Status::default()));
    daemon.push(&Event::Config(Config::default()));
    assert_eq!(window.next().0, "status");
    assert_eq!(window.next().0, "config");
    let snapshot = window.link.snapshot();
    assert_eq!(snapshot.banner, None);
    assert_eq!(snapshot.status, Some(Status::default()));
    assert_eq!(snapshot.config, Some(Config::default()));
}

#[test]
fn every_daemon_event_reaches_the_page_named_by_its_type() {
    let (_folder, window, mut daemon) = connected("events");
    let status = Status {
        m575_connected: Some(true),
        voyager_connected: Some(false),
        layer: Some(0),
        ..Status::default()
    };
    daemon.push(&Event::Status(status.clone()));
    assert_eq!(
        window.next(),
        ("status".into(), serde_json::to_value(&status).unwrap())
    );
    let mut config = Config::default();
    config.appearance.theme = Theme::Light;
    daemon.push(&Event::Config(config.clone()));
    let (name, payload) = window.next();
    assert_eq!(
        (name.as_str(), &payload["appearance"]),
        ("config", &json!({ "theme": "light" }))
    );
    daemon.push(&Event::Key {
        column: 3,
        row: 1,
        pressed: true,
    });
    assert_eq!(
        window.next(),
        (
            "key".into(),
            json!({ "column": 3, "row": 1, "pressed": true })
        )
    );
    daemon.push(&Event::Error {
        message: "no".into(),
    });
    assert_eq!(window.next(), ("error".into(), json!({ "message": "no" })));

    // A layer also updates the status line.
    daemon.push(&Event::Layer { index: 2 });
    assert_eq!(window.next(), ("layer".into(), json!({ "index": 2 })));
    let (name, payload) = window.next();
    assert_eq!((name.as_str(), &payload["layer"]), ("status", &json!(2)));
    assert_eq!(window.link.snapshot().status.unwrap().layer, Some(2));

    drop(daemon);
    let closed = "the daemon closed the connection";
    assert_eq!(window.next(), state(Some(closed)));
    assert_eq!(window.link.snapshot().status, None);
    assert_eq!(window.next(), state(Some(NOT_RUNNING)));
}

#[test]
fn requests_from_the_page_reach_the_daemon_as_sent() {
    let (_folder, window, mut daemon) = connected("requests");
    // The `request` argument of the `send` command, as `ui/` writes it.
    let sent = [
        (
            r#"{"type":"set_config","section":{"appearance":{"theme":"light"}}}"#,
            Request::SetConfig {
                section: Section::Appearance(Appearance {
                    theme: Theme::Light,
                }),
            },
        ),
        (
            r#"{"type":"select_profile","name":"voyager_mount"}"#,
            Request::SelectProfile {
                name: Profile::VoyagerMount,
            },
        ),
        (
            r#"{"type":"set_angle","degrees":35,"preview":true}"#,
            Request::SetAngle {
                degrees: 35,
                preview: true,
            },
        ),
    ];
    for (json, request) in sent {
        let parsed: Request = serde_json::from_str(json).unwrap();
        window.link.send(&parsed).unwrap();
        assert_eq!(daemon.request(), request);
    }
}

#[test]
fn a_daemon_on_another_protocol_version_asks_for_a_restart() {
    let folder = Folder::new("version");
    let listener = UnixListener::bind(folder.socket()).unwrap();
    let window = Window::start(&folder);
    let (mut daemon, _) = listener.accept().unwrap();
    let hello = Event::Hello {
        version: ipc::PROTOCOL_VERSION - 1,
    };
    daemon.write_all(ipc::line(&hello).as_bytes()).unwrap();
    let (name, payload) = window.next();
    assert_eq!(name, "state");
    assert!(
        payload["banner"]
            .as_str()
            .unwrap()
            .ends_with("restart the daemon")
    );
}
