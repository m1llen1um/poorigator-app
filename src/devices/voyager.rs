//! The Voyager: watched with zapp-core's `DeviceMonitor`, opened with `HidConnection`, and opened
//! again after a replug or a broken link.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};

use zapp_core::device::access::ACCESS_RETRY;
use zapp_core::device::ids::ZSA_VID;
use zapp_core::device::{AccessGrace, DeviceEvent, DeviceMonitor, Keyboard};
use zapp_core::hid::CMD_SET_LAYER;
use zapp_core::{HidConnection, HidEvent, ZappError};

use crate::daemon::Msg;

/// shortcut: a command waits up to this long on top of zapp's own 0 to 20 ms poll, because the
/// connection's events and our commands cannot be waited on together (`HidConnection` is not
/// `Sync`); own the hidapi link (SPEC S1 "Latency") if card 11's layer switch feels late.
const POLL: Duration = Duration::from_millis(5);
/// Waits between tries at a Voyager that is plugged in but will not open or whose link breaks,
/// doubling up to the max; back to the min once the link delivers an event.
const MIN_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// zapp's reader writes queued commands once per 20 ms poll, and `close` stops it without writing
/// the rest (SPEC S1), so the link stays open this long after the last command.
const FLUSH: Duration = Duration::from_millis(50);
/// The longest a stopping daemon waits for the link to close.
const CLOSE_WAIT: Duration = Duration::from_millis(500);

pub(crate) enum Input {
    Plugged {
        pid: u16,
    },
    Unplugged,
    SetLayer([u8; 2]),
    /// Close the link once the commands before this are written, then end; `done` hears it.
    Close(Sender<()>),
}

/// The command path to the Voyager. A command sent while it is away is dropped.
#[derive(Clone)]
pub struct Commands(pub(crate) Sender<Input>);

impl Commands {
    /// `CMD_SET_LAYER`: `[1, layer]` when `on`, else `[0, layer]`.
    pub fn set_layer(&self, on: bool, layer: u8) {
        let _ = self.0.send(Input::SetLayer([on.into(), layer]));
    }

    /// Writes the commands sent before, closes the link and ends the Voyager thread. Waits at
    /// most `CLOSE_WAIT`, so a stuck link cannot hold up the daemon's exit.
    pub fn close(self) {
        let (done, closed) = mpsc::channel();
        if self.0.send(Input::Close(done)).is_ok() {
            let _ = closed.recv_timeout(CLOSE_WAIT);
        }
    }
}

/// Starts watching USB for the Voyager; its connects and events reach `core`.
pub fn start(core: Sender<Msg>) -> Commands {
    let (tx, inputs) = mpsc::channel();
    let plugs = tx.clone();
    thread::spawn(move || watch(plugs));
    thread::spawn(move || run(inputs, core, |pid| HidConnection::open(ZSA_VID, pid)));
    Commands(tx)
}

/// Turns zapp's USB events into `Plugged` and `Unplugged` for one Voyager. `DeviceMonitor` first
/// reports the keyboards already attached, and its `recv` blocks with no stop: hence a thread.
fn watch(session: Sender<Input>) {
    loop {
        match DeviceMonitor::start() {
            Err(e) => eprintln!("poorigator daemon: cannot watch USB for the Voyager: {e}"),
            Ok(monitor) => {
                let mut voyager = None;
                while let Some(event) = monitor.recv() {
                    let input = match event {
                        DeviceEvent::KeyboardConnected {
                            id,
                            keyboard: Keyboard::Voyager,
                            pid,
                            ..
                        } if voyager.is_none() => {
                            voyager = Some(id);
                            Input::Plugged { pid }
                        }
                        DeviceEvent::KeyboardDisconnected { id } if voyager == Some(id) => {
                            voyager = None;
                            Input::Unplugged
                        }
                        _ => continue,
                    };
                    if session.send(input).is_err() {
                        return;
                    }
                }
                // The watch ended; a new one reports the Voyager again if it is still there.
                eprintln!("poorigator daemon: the USB watch stopped, starting it again");
                if session.send(Input::Unplugged).is_err() {
                    return;
                }
            }
        }
        thread::sleep(MIN_BACKOFF);
    }
}

/// Keeps one connection open while the Voyager is plugged in, relays its events to `core` and
/// sends it the commands. `open` is `HidConnection::open`, or a scripted link in tests.
pub(crate) fn run(
    inputs: Receiver<Input>,
    core: Sender<Msg>,
    mut open: impl FnMut(u16) -> Result<HidConnection, ZappError>,
) {
    let mut plugged = None;
    let mut conn: Option<HidConnection> = None;
    let mut grace = AccessGrace::default();
    let mut backoff = MIN_BACKOFF;
    let mut next_try = Instant::now();
    loop {
        if let Some(link) = &conn {
            match link.recv_timeout(POLL) {
                Some(HidEvent::Disconnected) => conn = None,
                None if link.is_closed() => conn = None, // its reader ended without a word
                Some(event) => {
                    backoff = MIN_BACKOFF; // the link works
                    let _ = core.send(Msg::Voyager(event));
                }
                None => {}
            }
            // Still plugged in: the open below starts a new connection after the back-off, so a
            // link that breaks at once (a failing write) is not reopened in a tight loop.
            if conn.is_none() {
                let _ = core.send(Msg::Voyager(HidEvent::Disconnected));
                next_try = Instant::now() + backoff;
                backoff = (backoff * 2).min(MAX_BACKOFF);
            }
        }

        let input = match (&conn, plugged) {
            (Some(_), _) => inputs.recv_timeout(Duration::ZERO),
            (None, Some(_)) => {
                inputs.recv_timeout(next_try.saturating_duration_since(Instant::now()))
            }
            (None, None) => inputs.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        match input {
            Ok(Input::Plugged { pid }) => {
                plugged = Some(pid);
                grace.reset();
                backoff = MIN_BACKOFF;
                next_try = Instant::now();
            }
            Ok(Input::Unplugged) => {
                plugged = None;
                if conn.take().is_some() {
                    let _ = core.send(Msg::Voyager(HidEvent::Disconnected));
                }
            }
            Ok(Input::SetLayer(params)) => {
                if let Some(link) = &conn {
                    link.send(CMD_SET_LAYER, &params);
                }
            }
            Ok(Input::Close(done)) => {
                if let Some(link) = conn.take() {
                    thread::sleep(FLUSH);
                    link.close();
                }
                let _ = done.send(());
                return;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }

        if let (None, Some(pid)) = (&conn, plugged)
            && Instant::now() >= next_try
        {
            match open(pid) {
                Ok(link) => {
                    conn = Some(link);
                    grace.reset();
                    let _ = core.send(Msg::VoyagerConnected);
                }
                // A Voyager that just appeared refuses until udev has set up its hidraw node.
                Err(_) if grace.retry(Instant::now()) => next_try = Instant::now() + ACCESS_RETRY,
                Err(e) => {
                    eprintln!(
                        "poorigator daemon: cannot open the Voyager: {e}; next try in {backoff:?}"
                    );
                    next_try = Instant::now() + backoff;
                    backoff = (backoff * 2).min(MAX_BACKOFF);
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod fake {
    //! A Voyager played by the test over zapp's `ReportLink`.

    use std::io;
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
    use std::time::Duration;

    use zapp_core::hid::ReportLink;

    // Wire bytes from zapp-hid-proto, which zapp-core does not re-export.
    pub const EVT_FIRMWARE_VERSION: u8 = 0x00;
    pub const EVT_LAYER_CHANGE: u8 = 0x05;
    pub const EVT_KEY_PRESSED: u8 = 0x06;
    const STOP_BIT: u8 = 0xFE;

    pub struct Link {
        reports: Receiver<Vec<u8>>,
        commands: Sender<[u8; 32]>,
    }

    impl ReportLink for Link {
        fn send(&mut self, report: &[u8; 32]) -> io::Result<()> {
            let _ = self.commands.send(*report);
            Ok(())
        }

        fn receive(&mut self, timeout: Duration) -> io::Result<Option<Vec<u8>>> {
            match self.reports.recv_timeout(timeout) {
                Ok(report) => Ok(Some(report)),
                Err(RecvTimeoutError::Timeout) => Ok(None),
                Err(RecvTimeoutError::Disconnected) => Err(io::Error::other("unplugged")),
            }
        }
    }

    /// The keyboard's side (reports to send, commands written to it) and the link for zapp.
    /// Dropping the report sender breaks the link.
    pub fn voyager() -> (Sender<Vec<u8>>, Receiver<[u8; 32]>, Link) {
        let (keyboard, reports) = mpsc::channel();
        let (commands, written) = mpsc::channel();
        (keyboard, written, Link { reports, commands })
    }

    pub fn report(event: u8, params: &[u8]) -> Vec<u8> {
        [&[event], params, &[STOP_BIT]].concat()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WAIT: Duration = Duration::from_secs(2);

    fn next(msgs: &Receiver<Msg>) -> &'static str {
        match msgs.recv_timeout(WAIT) {
            Ok(Msg::VoyagerConnected) => "connected",
            Ok(Msg::Voyager(HidEvent::Disconnected)) => "disconnected",
            Ok(_) => "other",
            Err(_) => "nothing",
        }
    }

    #[test]
    fn opens_again_after_the_link_breaks_and_stops_when_unplugged() {
        let (core, msgs) = mpsc::channel();
        let (links, opened) = mpsc::channel();
        let (tx, inputs) = mpsc::channel();
        thread::spawn(move || {
            run(inputs, core, move |_| {
                let link = opened.try_recv().map_err(|_| ZappError::NoKeyboardFound)?;
                Ok(HidConnection::over(link))
            })
        });

        let (keyboard, written, link) = fake::voyager();
        links.send(link).unwrap();
        tx.send(Input::Plugged { pid: 0x1977 }).unwrap();
        assert_eq!(next(&msgs), "connected");
        Commands(tx.clone()).set_layer(true, 3);
        let set_layer = std::iter::from_fn(|| written.recv_timeout(WAIT).ok())
            .find(|r| r[0] == CMD_SET_LAYER)
            .expect("CMD_SET_LAYER reaches the link");
        assert_eq!(&set_layer[..3], &[CMD_SET_LAYER, 1, 3]);

        drop(keyboard); // the link breaks while the Voyager stays plugged in
        assert_eq!(next(&msgs), "disconnected");
        let (_keyboard, _written, link) = fake::voyager();
        links.send(link).unwrap(); // found at once or on a retry within zapp's grace
        assert_eq!(next(&msgs), "connected");

        tx.send(Input::Unplugged).unwrap();
        assert_eq!(next(&msgs), "disconnected");
        let (_keyboard, _written, link) = fake::voyager();
        links.send(link).unwrap();
        assert!(
            msgs.recv_timeout(ACCESS_RETRY * 2).is_err(),
            "opened while unplugged"
        );
    }

    #[test]
    fn a_link_that_breaks_at_once_is_not_reopened_in_a_loop() {
        let (core, msgs) = mpsc::channel();
        let (tx, inputs) = mpsc::channel();
        thread::spawn(move || run(inputs, core, |_| Ok(HidConnection::over(fake::voyager().2))));
        tx.send(Input::Plugged { pid: 0x1977 }).unwrap();
        thread::sleep(MIN_BACKOFF / 2);
        let opened = msgs
            .try_iter()
            .filter(|m| matches!(m, Msg::VoyagerConnected));
        assert_eq!(opened.count(), 1);
    }
}
