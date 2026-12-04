//! zapp-core runs its protocol over any `ReportLink`, so Voyager events can be scripted without a
//! keyboard. Cards 07 and 11 test this way.

use std::io;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use zapp_core::hid::{CMD_SET_LAYER, ReportLink};
use zapp_core::{HidConnection, HidEvent};

// Wire bytes from zapp-hid-proto, which zapp-core does not re-export.
const EVT_FIRMWARE_VERSION: u8 = 0x00;
const EVT_LAYER_CHANGE: u8 = 0x05;
const EVT_KEY_PRESSED: u8 = 0x06;
const STOP_BIT: u8 = 0xFE;

/// A keyboard played by the test: reports come in on one channel, commands go out on another.
struct FakeVoyager {
    reports: Receiver<Vec<u8>>,
    commands: Sender<[u8; 32]>,
}

impl ReportLink for FakeVoyager {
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

fn report(event: u8, params: &[u8]) -> Vec<u8> {
    [&[event], params, &[STOP_BIT]].concat()
}

#[test]
fn a_scripted_link_carries_voyager_events_both_ways() {
    let wait = Duration::from_secs(2);
    let (keyboard, reports) = mpsc::channel();
    let (commands, written) = mpsc::channel();
    let voyager = HidConnection::over(FakeVoyager { reports, commands });

    keyboard
        .send(report(EVT_FIRMWARE_VERSION, b"abcd/efgh"))
        .unwrap();
    keyboard.send(report(EVT_LAYER_CHANGE, &[2])).unwrap();
    keyboard.send(report(EVT_KEY_PRESSED, &[3, 1])).unwrap();
    assert_eq!(
        voyager.recv_timeout(wait),
        Some(HidEvent::FirmwareVersion {
            layout_id: "abcd".into(),
            revision_id: "efgh".into()
        })
    );
    assert_eq!(voyager.recv_timeout(wait), Some(HidEvent::LayerChanged(2)));
    assert_eq!(
        voyager.recv_timeout(wait),
        Some(HidEvent::Key {
            column: 3,
            row: 1,
            pressed: true
        })
    );

    voyager.send(CMD_SET_LAYER, &[1, 3]);
    let set_layer = std::iter::from_fn(|| written.recv_timeout(wait).ok())
        .find(|r| r[0] == CMD_SET_LAYER)
        .expect("CMD_SET_LAYER reaches the link");
    assert_eq!(&set_layer[..3], &[CMD_SET_LAYER, 1, 3]);

    drop(keyboard); // unplug
    assert_eq!(voyager.recv_timeout(wait), Some(HidEvent::Disconnected));
}
