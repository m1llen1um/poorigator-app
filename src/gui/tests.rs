//! The window's state against a fake daemon on a temporary socket. Not the real daemon code: it
//! opens devices and Hyprland unless told otherwise through the environment.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use super::{Link, NOT_RUNNING, status_bar};
use crate::config::{Config, Key};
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

/// Polls the link until `done` holds, for at most 5 s (the link retries every second).
fn wait(link: &mut Link, what: &str, done: impl Fn(&Link) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        link.poll();
        if done(link) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for: {what}");
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn shows_the_banner_without_a_daemon_and_hides_it_once_the_daemon_starts() {
    let folder = Folder::new("start");
    let mut link = Link::start(folder.socket(), || {});
    wait(&mut link, "the not-running banner", |l| {
        l.banner() == Some(NOT_RUNNING)
    });
    assert!(NOT_RUNNING.contains("systemctl --user start poorigator"));
    assert_eq!(status_bar(link.status.as_ref())[2], "Profile: unknown");

    let mut daemon = Fake::accept(UnixListener::bind(folder.socket()).unwrap());
    wait(&mut link, "the banner to go away", |l| l.banner().is_none());
    daemon.push(&Event::Status(Status::default()));
    daemon.push(&Event::Config(Config::default()));
    wait(&mut link, "the daemon's status and settings", |l| {
        status_bar(l.status.as_ref())[2] == "Profile: regular" && l.config.is_some()
    });
}

#[test]
fn status_bar_follows_the_daemon_and_clears_when_it_goes_away() {
    let folder = Folder::new("status");
    let listener = UnixListener::bind(folder.socket()).unwrap();
    let mut link = Link::start(folder.socket(), || {});
    let mut daemon = Fake::accept(listener);

    daemon.push(&Event::Status(Status {
        m575_connected: Some(true),
        voyager_connected: Some(true),
        active_profile: Profile::Regular,
        layer: Some(0),
        ..Status::default()
    }));
    wait(&mut link, "both devices and the profile", |l| {
        status_bar(l.status.as_ref())
            == [
                "M575: connected",
                "Voyager: connected",
                "Profile: regular",
                "Layer: 0",
            ]
    });

    daemon.push(&Event::Layer { index: 2 });
    wait(&mut link, "the new layer", |l| {
        status_bar(l.status.as_ref())[3] == "Layer: 2"
    });

    let request = Request::SelectProfile {
        name: Profile::VoyagerMount,
    };
    link.send(&request);
    assert_eq!(daemon.request(), request);

    drop(daemon);
    wait(&mut link, "the banner after the daemon went away", |l| {
        l.banner().is_some() && l.status.is_none()
    });
    assert_eq!(status_bar(link.status.as_ref())[0], "M575: unknown");
}

#[test]
fn status_bar_gives_the_reason_the_m575_is_not_read() {
    let status = Status {
        m575_connected: Some(false),
        m575_problem: Some("found but not readable (udev rule installed?)".into()),
        ..Status::default()
    };
    assert_eq!(
        status_bar(Some(&status))[0],
        "M575: found but not readable (udev rule installed?)"
    );
}

#[test]
fn keeps_the_keys_held_down_and_forgets_them_when_the_daemon_goes_away() {
    let folder = Folder::new("keys");
    let listener = UnixListener::bind(folder.socket()).unwrap();
    let mut link = Link::start(folder.socket(), || {});
    let mut daemon = Fake::accept(listener);
    let key = |column, row, pressed| Event::Key {
        column,
        row,
        pressed,
    };

    daemon.push(&key(4, 4, true));
    daemon.push(&key(0, 1, true));
    daemon.push(&key(4, 4, false));
    wait(&mut link, "one key held", |l| {
        l.pressed == [Key { column: 0, row: 1 }]
    });

    drop(daemon);
    wait(&mut link, "no key held without a daemon", |l| {
        l.banner().is_some() && l.pressed.is_empty()
    });
}
