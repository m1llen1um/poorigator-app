//! Runs the real `poorigator daemon` with its config and runtime folders pointed at a temporary
//! folder, and talks to it over its socket.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};

use poorigator::config::{self, Key, Section};
use poorigator::ipc::{self, Event, Reader, Request, Status, Writer};

/// A temporary folder with `config/` and `run/`, removed on drop.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("poorigator-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("run")).unwrap();
        Folder(dir)
    }
    fn config(&self) -> PathBuf {
        self.0.join("config/poorigator/config.toml")
    }
    fn socket(&self) -> PathBuf {
        self.0.join("run/poorigator.sock")
    }
    fn daemon(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_poorigator"));
        cmd.arg("daemon")
            .env("XDG_CONFIG_HOME", self.0.join("config"))
            .env("XDG_RUNTIME_DIR", self.0.join("run"))
            // No Hyprland under run/: the angle never reaches the real one.
            .env("HYPRLAND_INSTANCE_SIGNATURE", "test")
            .env("POORIGATOR_NO_DEVICES", "1")
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        cmd
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A running daemon, killed on drop.
struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(folder: &Folder) -> (Daemon, Writer, Reader) {
    let daemon = Daemon(folder.daemon().stderr(Stdio::null()).spawn().unwrap());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match ipc::connect(&folder.socket()) {
            Ok((writer, reader)) => return (daemon, writer, reader),
            Err(e) if Instant::now() > deadline => panic!("daemon did not answer: {e}"),
            Err(_) => sleep(Duration::from_millis(20)),
        }
    }
}

fn ask(writer: &mut Writer, reader: &mut Reader, request: &Request) -> Event {
    writer.send(request).unwrap();
    reader.recv().unwrap()
}

fn status(writer: &mut Writer, reader: &mut Reader) -> Status {
    match ask(writer, reader, &Request::GetStatus) {
        Event::Status(status) => status,
        other => panic!("expected status, got {other:?}"),
    }
}

fn wait_exit(mut child: Child) -> Output {
    let deadline = Instant::now() + Duration::from_secs(5);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("process did not exit");
        }
        sleep(Duration::from_millis(20));
    }
    child.wait_with_output().unwrap()
}

#[test]
fn first_start_writes_the_default_settings_file() {
    let folder = Folder::new("first-start");
    let (_daemon, mut w, mut r) = start(&folder);
    assert_eq!(
        fs::read_to_string(folder.config()).unwrap(),
        config::DEFAULT_TOML
    );
    assert_eq!(status(&mut w, &mut r).config_problem, None);
}

#[test]
fn broken_settings_file_is_kept_and_reported() {
    let folder = Folder::new("broken");
    fs::create_dir_all(folder.config().parent().unwrap()).unwrap();
    fs::write(folder.config(), "[profiles\nregular = ").unwrap();
    let (_daemon, mut w, mut r) = start(&folder);

    let problem = status(&mut w, &mut r).config_problem.expect("a problem");
    assert!(problem.contains("config.toml"), "{problem}");
    assert_eq!(
        ask(&mut w, &mut r, &Request::GetConfig),
        Event::Config(config::Config::default())
    );
    let section = Section::Scroll(config::Scroll::default());
    assert!(matches!(
        ask(&mut w, &mut r, &Request::SetConfig { section }),
        Event::Error { .. }
    ));
    assert_eq!(
        fs::read_to_string(folder.config()).unwrap(),
        "[profiles\nregular = "
    );
}

#[test]
fn get_status_answers_with_a_status_line_of_nulls() {
    let folder = Folder::new("status");
    let _daemon = start(&folder).0;
    let stream = UnixStream::connect(folder.socket()).unwrap();
    let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
    assert_eq!(
        lines.next().unwrap().unwrap(),
        format!(r#"{{"type":"hello","version":{}}}"#, ipc::PROTOCOL_VERSION)
    );
    (&stream).write_all(b"{\"type\":\"get_status\"}\n").unwrap();
    let status: serde_json::Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    assert_eq!(status["type"], "status");
    assert_eq!(status["active_profile"], "regular");
    assert_eq!(status["profile_mode"], "manual");
    assert_eq!(status["angle"], 0);
    for field in ["m575_connected", "voyager_connected", "layer"] {
        assert!(status[field].is_null(), "{field} in {status}");
    }
    for field in ["layout_id", "layout_revision"] {
        assert!(status.get(field).is_none(), "{field} in {status}");
    }
    assert!(status["mouse_layer_idle"].is_string(), "{status}");
}

#[test]
fn second_daemon_exits_with_a_message() {
    let folder = Folder::new("second");
    let _first = start(&folder);
    let second = wait_exit(folder.daemon().spawn().unwrap());
    assert!(!second.status.success());
    let message = String::from_utf8_lossy(&second.stderr);
    assert!(message.contains("already running"), "{message}");
}

#[test]
fn sigterm_and_sigint_stop_the_daemon_with_code_0() {
    for signal in ["TERM", "INT"] {
        let folder = Folder::new(&format!("stop-{signal}"));
        let (mut daemon, _w, _r) = start(&folder);
        let pid = daemon.0.id().to_string();
        let kill = Command::new("kill")
            .args([&format!("-{signal}"), &pid])
            .status();
        assert!(kill.unwrap().success());
        let sent = Instant::now();
        let status = loop {
            if let Some(status) = daemon.0.try_wait().unwrap() {
                break status;
            }
            assert!(
                sent.elapsed() < Duration::from_secs(1),
                "SIG{signal}: still running"
            );
            sleep(Duration::from_millis(10));
        };
        assert_eq!(status.code(), Some(0), "SIG{signal}");
    }
}

#[test]
fn stale_socket_file_is_replaced() {
    let folder = Folder::new("stale");
    drop(UnixListener::bind(folder.socket()).unwrap());
    assert!(folder.socket().exists());
    let (_daemon, mut w, mut r) = start(&folder);
    status(&mut w, &mut r);
}

#[test]
fn set_config_saves_the_section_and_pushes_the_status() {
    let folder = Folder::new("set-config");
    let (_daemon, mut w, mut r) = start(&folder);
    let (_other_w, mut other) = ipc::connect(&folder.socket()).unwrap();
    let section = config::MouseLayer {
        layer: Some(3),
        key: Some(Key { column: 6, row: 3 }),
        ..Default::default()
    };
    w.send(&Request::SetConfig {
        section: Section::MouseLayer(section.clone()),
    })
    .unwrap();

    for reader in [&mut r, &mut other] {
        match reader.recv().unwrap() {
            Event::Status(status) => assert_eq!(status.mouse_layer_idle, None),
            e => panic!("expected status, got {e:?}"),
        }
    }
    let Event::Config(reply) = r.recv().unwrap() else {
        panic!("expected config")
    };
    assert_eq!(reply.mouse_layer, section);
    // The other window gets the new settings too, so its next edit does not undo this one.
    assert_eq!(other.recv().unwrap(), Event::Config(reply.clone()));
    let saved = config::load_or_create(&folder.config());
    assert_eq!(saved, (reply, None));
}

#[test]
fn set_angle_without_hyprland_is_reported_and_bad_lines_get_an_error() {
    let folder = Folder::new("set-angle");
    let (_daemon, mut w, mut r) = start(&folder);
    let request = Request::SetAngle {
        degrees: 35,
        preview: true,
    };
    let Event::Status(status) = ask(&mut w, &mut r, &request) else {
        panic!("expected status")
    };
    assert_eq!(status.angle, Some(35));
    let problem = status.rotation_problem.expect("no Hyprland here");
    assert!(problem.contains("cannot reach Hyprland"), "{problem}");

    let stream = UnixStream::connect(folder.socket()).unwrap();
    let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
    lines.next();
    (&stream).write_all(b"not json\n").unwrap();
    assert!(lines.next().unwrap().unwrap().contains(r#""type":"error""#));
}
