//! Spike S4 (card 05): grab the M575, send its ball motion on as wheel events through a uinput
//! virtual device, then give the mouse back.
//!
//!   spike_scroll                  grab the M575 for --seconds; the ball scrolls
//!   spike_scroll --virtual-only   no M575 needed: create the virtual device, send a few motion
//!                                 and wheel events, keep the device for --seconds
//!
//! For the `kill -9` check run the built binary (target/debug/examples/spike_scroll), not
//! `cargo run`: killing cargo leaves the example running.

use std::{
    io,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

use clap::Parser;
use evdev::{
    AttributeSet, BusType, Device, EventSummary, EventType, InputEvent, InputId, KeyCode,
    RelativeAxisCode as Rel, SynchronizationCode, uinput::VirtualDevice,
};

const M575: (u16, u16) = (0x046d, 0xb027);
const NAME: &str = "poorigator scroll";
/// Hi-res wheel units in one wheel detent (kernel convention).
const DETENT: i32 = 120;

#[derive(Parser)]
struct Args {
    /// Only create the virtual device and send test events (no M575 needed).
    #[arg(long)]
    virtual_only: bool,
    /// How long to grab the M575 (or keep the virtual device with --virtual-only).
    #[arg(long, default_value_t = 10)]
    seconds: u64,
    /// Hi-res wheel units per ball count (120 units = one detent).
    #[arg(long, default_value_t = 4)]
    units_per_count: i32,
}

fn main() -> io::Result<()> {
    let args = Args::parse();
    let mut out = virtual_device()?;
    for node in out.enumerate_dev_nodes_blocking()? {
        println!("virtual device '{NAME}' at {}", node?.display());
    }
    println!("pid {}", std::process::id());
    let time = Duration::from_secs(args.seconds);
    if args.virtual_only {
        test_events(&mut out, time)
    } else {
        grab_and_scroll(&mut out, time, args.units_per_count)
    }
}

/// A mouse-shaped device: REL_X/REL_Y and buttons make udev and libinput treat it as a pointer.
fn virtual_device() -> io::Result<VirtualDevice> {
    VirtualDevice::builder()?
        .name(NAME)
        .input_id(InputId::new(BusType::BUS_VIRTUAL, 0, 0, 1))
        .with_relative_axes(&AttributeSet::from_iter([
            Rel::REL_X,
            Rel::REL_Y,
            Rel::REL_WHEEL,
            Rel::REL_HWHEEL,
            Rel::REL_WHEEL_HI_RES,
            Rel::REL_HWHEEL_HI_RES,
        ]))?
        .with_keys(&AttributeSet::from_iter([
            KeyCode::BTN_LEFT,
            KeyCode::BTN_RIGHT,
            KeyCode::BTN_MIDDLE,
            KeyCode::BTN_SIDE,
            KeyCode::BTN_EXTRA,
        ]))?
        .build()
}

fn find_m575() -> Option<(PathBuf, Device)> {
    // enumerate() silently skips nodes it cannot open, so "not readable" looks like "not found".
    evdev::enumerate().find(|(_, d)| {
        let id = d.input_id();
        (id.vendor(), id.product()) == M575
            && d.supported_relative_axes()
                .is_some_and(|r| r.contains(Rel::REL_X))
    })
}

fn grab_and_scroll(
    out: &mut VirtualDevice,
    time: Duration,
    units_per_count: i32,
) -> io::Result<()> {
    let (path, mut m575) = find_m575().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "M575 not found or not readable: is it connected, and is packaging/70-poorigator.rules installed?",
        )
    })?;
    println!(
        "M575 at {}: grabbed for {}s",
        path.display(),
        time.as_secs()
    );
    m575.set_nonblocking(true)?;
    m575.grab()?;
    let mut scroll = Scroll::default();
    let (mut dx, mut dy, mut batch) = (0, 0, Vec::new());
    let start = Instant::now();
    while start.elapsed() < time {
        let events = match m575.fetch_events() {
            Ok(events) => events,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                // shortcut: polling with a sleep, fine for a spike; the daemon waits on the fd.
                thread::sleep(Duration::from_millis(4));
                continue;
            }
            Err(e) => return Err(e),
        };
        for ev in events {
            match ev.destructure() {
                EventSummary::RelativeAxis(_, Rel::REL_X, v) => dx += v,
                EventSummary::RelativeAxis(_, Rel::REL_Y, v) => dy += v,
                EventSummary::Synchronization(_, SynchronizationCode::SYN_REPORT, _) => {
                    // Ball down (REL_Y > 0) scrolls down (wheel < 0); ball right scrolls right.
                    batch.extend(scroll.events(-dy * units_per_count, dx * units_per_count));
                    if !batch.is_empty() {
                        out.emit(&batch)?;
                    }
                    (dx, dy) = (0, 0);
                    batch.clear();
                }
                // Buttons and the M575's own wheel pass through unchanged.
                EventSummary::Key(..) | EventSummary::RelativeAxis(..) => batch.push(ev),
                _ => {}
            }
        }
    }
    m575.ungrab()?;
    println!("released");
    Ok(())
}

fn test_events(out: &mut VirtualDevice, time: Duration) -> io::Result<()> {
    thread::sleep(Duration::from_secs(1)); // let the compositor open the new device
    out.emit(&[rel(Rel::REL_X, 40)])?;
    thread::sleep(Duration::from_secs(2));
    out.emit(&[rel(Rel::REL_X, -40)])?;
    let mut scroll = Scroll::default();
    // Three detents down, then three up, in small hi-res steps.
    for step in [-24; 15].into_iter().chain([24; 15]) {
        out.emit(&scroll.events(step, 0))?;
        thread::sleep(Duration::from_millis(20));
    }
    println!(
        "test events sent; keeping the device for {}s",
        time.as_secs()
    );
    thread::sleep(time);
    Ok(())
}

fn rel(code: Rel, value: i32) -> InputEvent {
    InputEvent::new(EventType::RELATIVE.0, code.0, value)
}

/// Hi-res wheel units carried over until they make a whole detent.
#[derive(Default)]
struct Detents(i32);

impl Detents {
    fn add(&mut self, units: i32) -> i32 {
        self.0 += units;
        let whole = self.0 / DETENT;
        self.0 -= whole * DETENT;
        whole
    }
}

#[derive(Default)]
struct Scroll {
    vertical: Detents,
    horizontal: Detents,
}

impl Scroll {
    /// Hi-res wheel events for these units (positive = up / right), plus the legacy
    /// REL_WHEEL / REL_HWHEEL every 120 units, as the kernel reports a hi-res mouse.
    fn events(&mut self, vertical: i32, horizontal: i32) -> Vec<InputEvent> {
        let mut events = Vec::new();
        for (units, hi_res, legacy, detents) in [
            (
                vertical,
                Rel::REL_WHEEL_HI_RES,
                Rel::REL_WHEEL,
                &mut self.vertical,
            ),
            (
                horizontal,
                Rel::REL_HWHEEL_HI_RES,
                Rel::REL_HWHEEL,
                &mut self.horizontal,
            ),
        ] {
            if units == 0 {
                continue;
            }
            events.push(rel(hi_res, units));
            let whole = detents.add(units);
            if whole != 0 {
                events.push(rel(legacy, whole));
            }
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detents_carry_the_remainder_both_ways() {
        let mut d = Detents::default();
        assert_eq!(
            [d.add(60), d.add(60), d.add(-300), d.add(-60)],
            [0, 1, -2, -1]
        );
    }
}
