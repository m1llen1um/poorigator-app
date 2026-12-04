//! The M575: found in sysfs by its ids, read through evdev, picked up again after it sleeps or
//! reconnects over Bluetooth (its event node goes away and a new one appears).

use std::fs;
use std::io::{self, ErrorKind};
use std::os::fd::AsFd;
use std::path::Path;
use std::sync::mpsc::Sender;
use std::thread;
use std::time::Duration;

use evdev::{Device, EventType};

use crate::daemon::Msg;

/// shortcut: sysfs is rescanned this often while the M575 is away or unreadable, so it is picked
/// up up to this late; watch udev (crate `udev`) instead if that delay is ever noticed.
const RESCAN: Duration = Duration::from_secs(1);

/// The `eventN` node under `sys_input` (normally `/sys/class/input`) whose device has the ids
/// `usb_id` (`"046d:b027"`) and moves the pointer (`REL_X`). Reads sysfs only, so it also finds a
/// node the user cannot open, which `evdev::enumerate()` would skip without a word.
pub fn find(sys_input: &Path, usb_id: &str) -> Option<String> {
    let usb_id = usb_id.trim().to_ascii_lowercase();
    let (vendor, product) = usb_id.split_once(':')?;
    let read = |node: &Path, file: &str| {
        fs::read_to_string(node.join("device").join(file)).map(|s| s.trim().to_string())
    };
    // The bitmap is hex words, the lowest last; REL_X is bit 0.
    let has_rel_x = |rel: String| {
        let low = rel.rsplit(' ').next().unwrap_or_default();
        u64::from_str_radix(low, 16).is_ok_and(|bits| bits & 1 == 1)
    };
    fs::read_dir(sys_input)
        .ok()?
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("event"))
        .filter(|entry| {
            let node = entry.path();
            read(&node, "id/vendor").is_ok_and(|v| v == vendor)
                && read(&node, "id/product").is_ok_and(|p| p == product)
                && read(&node, "capabilities/rel").is_ok_and(has_rel_x)
        })
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .min()
}

/// Keeps the M575 open while it is there and sends its motion and buttons to the core. Returns
/// only when the core is gone.
pub fn watch(usb_id: String, core: Sender<Msg>) {
    loop {
        let problem = match find(Path::new("/sys/class/input"), &usb_id) {
            None => None,
            Some(node) => match open(&Path::new("/dev/input").join(&node)) {
                Ok((device, file)) => {
                    let connected = Msg::M575 {
                        file: Some(Box::new(file)),
                        problem: None,
                    };
                    if core.send(connected).is_err() {
                        return;
                    }
                    eprintln!(
                        "poorigator daemon: M575 {node} closed: {}",
                        read(device, &core)
                    );
                    None
                }
                Err(e) if e.kind() == ErrorKind::PermissionDenied => {
                    Some("found but not readable (udev rule installed?)".into())
                }
                Err(e) => Some(format!("found but cannot open /dev/input/{node}: {e}")),
            },
        };
        if core
            .send(Msg::M575 {
                file: None,
                problem,
            })
            .is_err()
        {
            return;
        }
        thread::sleep(RESCAN);
    }
}

/// The device for `read`, and a second handle on the same open file for the core: a grab through
/// it holds while `read` blocks, and ends when the node goes away (card 07). Close-on-exec, like
/// every fd Rust opens, so no child process can keep the grab (spike S4).
fn open(path: &Path) -> io::Result<(Device, Device)> {
    let device = Device::open(path)?;
    let file = Device::from_fd(device.as_fd().try_clone_to_owned()?)?;
    Ok((device, file))
}

/// Forwards relative motion (ball and wheel) and buttons until the node goes away.
fn read(mut device: Device, core: &Sender<Msg>) -> io::Error {
    loop {
        let events = match device.fetch_events() {
            Ok(events) => events,
            Err(e) => return e,
        };
        for event in events {
            if matches!(event.event_type(), EventType::RELATIVE | EventType::KEY)
                && core.send(Msg::M575Input(event)).is_err()
            {
                return io::Error::other("the daemon stopped");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(sys: &Path, name: &str, vendor: &str, product: &str, rel: &str) {
        let device = sys.join(name).join("device");
        fs::create_dir_all(device.join("id")).unwrap();
        fs::create_dir_all(device.join("capabilities")).unwrap();
        fs::write(device.join("id/vendor"), format!("{vendor}\n")).unwrap();
        fs::write(device.join("id/product"), format!("{product}\n")).unwrap();
        fs::write(device.join("capabilities/rel"), format!("{rel}\n")).unwrap();
    }

    #[test]
    fn finds_the_pointer_node_with_the_configured_ids() {
        let sys = std::env::temp_dir().join(format!("poorigator-{}-sys", std::process::id()));
        let _ = fs::remove_dir_all(&sys);
        node(&sys, "event3", "05ac", "024f", "1943"); // another mouse
        node(&sys, "event7", "046d", "b027", "1040"); // the M575's wheel-only node
        node(&sys, "event9", "046d", "b027", "1943"); // the M575's pointer
        fs::create_dir_all(sys.join("input9")).unwrap(); // not an event node

        assert_eq!(find(&sys, "046d:b027"), Some("event9".into()));
        assert_eq!(find(&sys, " 046D:B027 "), Some("event9".into()));
        assert_eq!(find(&sys, "046d:c52b"), None);
        assert_eq!(find(&sys, "nonsense"), None);
        assert_eq!(find(&sys.join("missing"), "046d:b027"), None);
        fs::remove_dir_all(&sys).unwrap();
    }
}
