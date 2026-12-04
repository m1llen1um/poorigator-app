//! Ball scrolling (F4): while the scroll key is held the M575 is grabbed, and its motion goes out
//! as wheel events through a virtual device. `Wheel` is the pure conversion, `Scroll` the grab.

use std::io;

use evdev::uinput::VirtualDevice;
use evdev::{
    AttributeSet, BusType, Device, EventSummary, EventType, InputEvent, InputId, KeyCode,
    RelativeAxisCode as Rel,
};

/// Hi-res wheel units in one notch (kernel convention).
const NOTCH: i32 = 120;
/// Wheel units per ball count at speed 1.
/// shortcut: spike S4's guess, not tried on the M575 yet; tune it there (card 12 Result).
const UNITS_PER_COUNT: f64 = 4.0;

/// `poorigator scroll` (Hyprland: `poorigator-scroll`). `REL_X`/`REL_Y` are never sent: with the
/// buttons they make udev and libinput take it as a mouse (spike S4).
pub fn virtual_device() -> io::Result<VirtualDevice> {
    VirtualDevice::builder()?
        .name("poorigator scroll")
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

/// The M575's open file. Tests use a fake.
pub trait Grab: Send {
    fn set_grab(&mut self, on: bool) -> io::Result<()>;
}

impl Grab for Device {
    fn set_grab(&mut self, on: bool) -> io::Result<()> {
        if on { self.grab() } else { self.ungrab() }
    }
}

/// The virtual device. Tests use a fake.
pub trait Output: Send {
    fn emit(&mut self, events: &[InputEvent]) -> io::Result<()>;
}

impl Output for VirtualDevice {
    fn emit(&mut self, events: &[InputEvent]) -> io::Result<()> {
        VirtualDevice::emit(self, events)
    }
}

/// Ball counts to wheel events, keeping what is not sent yet. Index 0 is vertical, 1 horizontal.
#[derive(Default)]
pub struct Wheel {
    /// Wheel units not sent yet, fractions included.
    units: [f64; 2],
    /// Hi-res units sent since the last whole notch.
    notch: [i32; 2],
}

impl Wheel {
    /// `dx`, `dy`: ball counts, right and down positive. `angle`: whole degrees, clockwise.
    pub fn events(&mut self, angle: i32, speed: f64, dx: i32, dy: i32) -> Vec<InputEvent> {
        let (sin, cos) = f64::from(angle).to_radians().sin_cos();
        let (dx, dy) = (f64::from(dx), f64::from(dy));
        // libinput's rotation matrix: clockwise on screen, where y points down.
        let (x, y) = (cos * dx - sin * dy, sin * dx + cos * dy);
        let scale = UNITS_PER_COUNT * speed;
        // Ball up (y < 0) scrolls up (wheel > 0), ball right scrolls right (spike S4).
        let moved = [-y * scale, x * scale];
        let axes = [
            (Rel::REL_WHEEL_HI_RES, Rel::REL_WHEEL),
            (Rel::REL_HWHEEL_HI_RES, Rel::REL_HWHEEL),
        ];
        let mut events = Vec::new();
        for (i, (hi_res, notch)) in axes.into_iter().enumerate() {
            self.units[i] += moved[i];
            let units = self.units[i].trunc() as i32;
            if units == 0 {
                continue;
            }
            self.units[i] -= f64::from(units);
            events.push(InputEvent::new(EventType::RELATIVE.0, hi_res.0, units));
            // The classic wheel event once per whole notch, as the kernel reports a hi-res mouse.
            self.notch[i] += units;
            let whole = self.notch[i] / NOTCH;
            self.notch[i] -= whole * NOTCH;
            if whole != 0 {
                events.push(InputEvent::new(EventType::RELATIVE.0, notch.0, whole));
            }
        }
        events
    }
}

/// The grab: on while the scroll key is held, the M575 is open and the virtual device exists.
#[derive(Default)]
pub struct Scroll {
    /// The virtual device; `None` when the devices are not watched or it could not be made.
    pub out: Option<Box<dyn Output>>,
    m575: Option<Box<dyn Grab>>,
    held: bool,
    grabbed: bool,
    /// Buttons pressed through `out`: released before every ungrab, so none stays down.
    buttons: Vec<KeyCode>,
    wheel: Wheel,
}

impl Scroll {
    /// The M575 was opened, or went away (`None`; its grab went with it). A new one is grabbed at
    /// once if the key is still held.
    pub fn m575(&mut self, file: Option<Box<dyn Grab>>) {
        self.release_buttons(); // a gone M575 never sends their releases
        self.grabbed = false;
        self.m575 = file;
        self.update();
    }

    /// The scroll key went down or up.
    pub fn key(&mut self, held: bool) {
        self.held = held;
        self.update();
    }

    /// One M575 event. While grabbed, ball motion becomes wheel steps and the rest (buttons, the
    /// M575's own wheel) goes out unchanged.
    pub fn input(&mut self, event: InputEvent, angle: i32, speed: f64) {
        let Some(out) = self.out.as_mut().filter(|_| self.grabbed) else {
            return;
        };
        let events = match event.destructure() {
            EventSummary::RelativeAxis(_, Rel::REL_X, dx) => self.wheel.events(angle, speed, dx, 0),
            EventSummary::RelativeAxis(_, Rel::REL_Y, dy) => self.wheel.events(angle, speed, 0, dy),
            EventSummary::Key(_, code, value) => {
                self.buttons.retain(|&b| b != code);
                if value != 0 {
                    self.buttons.push(code);
                }
                vec![event]
            }
            _ => vec![event],
        };
        if !events.is_empty()
            && let Err(e) = out.emit(&events)
        {
            eprintln!("poorigator daemon: cannot send to the virtual scroll device: {e}");
        }
    }

    fn update(&mut self) {
        let want = self.held && self.out.is_some();
        if want == self.grabbed || self.m575.is_none() {
            return;
        }
        if !want {
            self.release_buttons();
        }
        let result = self
            .m575
            .as_mut()
            .map_or(Ok(()), |m575| m575.set_grab(want));
        // A failed release means the grab is gone already (the node went away).
        self.grabbed = want && result.is_ok();
        self.wheel = Wheel::default();
        if let Err(e) = result {
            let what = if want { "grab" } else { "release" };
            eprintln!("poorigator daemon: cannot {what} the M575: {e}");
        }
    }

    fn release_buttons(&mut self) {
        let ups: Vec<_> = (self.buttons.drain(..))
            .map(|code| InputEvent::new(EventType::KEY.0, code.0, 0))
            .collect();
        if let Some(out) = self.out.as_mut().filter(|_| !ups.is_empty())
            && let Err(e) = out.emit(&ups)
        {
            eprintln!("poorigator daemon: cannot release buttons on the virtual device: {e}");
        }
    }
}

/// Every exit the daemon controls (the core loop ending, also on SIGTERM and SIGINT, a panic
/// unwinding) releases the M575 here. `kill -9` or a crash leaves it to the kernel, which drops
/// the grab with the last fd.
impl Drop for Scroll {
    fn drop(&mut self) {
        self.key(false);
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::mpsc::{self, Receiver, Sender};

    pub fn rel(code: Rel, value: i32) -> InputEvent {
        InputEvent::new(EventType::RELATIVE.0, code.0, value)
    }

    pub fn button(code: KeyCode, value: i32) -> InputEvent {
        InputEvent::new(EventType::KEY.0, code.0, value)
    }

    /// What the fake devices were asked to do, in order.
    #[derive(Debug, PartialEq)]
    pub enum Did {
        Grab(bool),
        Emit(Vec<InputEvent>),
    }

    pub struct Fake(pub Sender<Did>);

    impl Grab for Fake {
        fn set_grab(&mut self, on: bool) -> io::Result<()> {
            let _ = self.0.send(Did::Grab(on));
            Ok(())
        }
    }

    impl Output for Fake {
        fn emit(&mut self, events: &[InputEvent]) -> io::Result<()> {
            let _ = self.0.send(Did::Emit(events.to_vec()));
            Ok(())
        }
    }

    /// A `Scroll` with a fake virtual device and a fake M575, both logging to the receiver.
    pub fn fake() -> (Scroll, Receiver<Did>) {
        let (tx, log) = mpsc::channel();
        let mut scroll = Scroll::default();
        scroll.out = Some(Box::new(Fake(tx.clone())));
        scroll.m575(Some(Box::new(Fake(tx))));
        (scroll, log)
    }

    #[test]
    fn one_notch_of_ball_up_scrolls_one_notch_up() {
        // 30 counts at 4 units each = 120 wheel units.
        let events = Wheel::default().events(0, 1.0, 0, -30);
        let up = [rel(Rel::REL_WHEEL_HI_RES, 120), rel(Rel::REL_WHEEL, 1)];
        assert_eq!(events, up);
    }

    #[test]
    fn at_90_degrees_the_same_movement_scrolls_sideways() {
        // Clockwise as libinput: the ball's "up" now points right on screen.
        let events = Wheel::default().events(90, 1.0, 0, -30);
        let right = [rel(Rel::REL_HWHEEL_HI_RES, 120), rel(Rel::REL_HWHEEL, 1)];
        assert_eq!(events, right);
        let events = Wheel::default().events(90, 1.0, 30, 0);
        let down = [rel(Rel::REL_WHEEL_HI_RES, -120), rel(Rel::REL_WHEEL, -1)];
        assert_eq!(events, down);
    }

    #[test]
    fn small_movements_send_hi_res_steps_and_carry_the_rest() {
        let mut wheel = Wheel::default();
        let step = [rel(Rel::REL_WHEEL_HI_RES, 40)];
        assert_eq!(wheel.events(0, 1.0, 0, -10), step);
        assert_eq!(wheel.events(0, 1.0, 0, -10), step);
        let notch = [rel(Rel::REL_WHEEL_HI_RES, 40), rel(Rel::REL_WHEEL, 1)];
        assert_eq!(wheel.events(0, 1.0, 0, -10), notch);
        // Less than one wheel unit waits for more: 0.4 per count at speed 0.1.
        assert_eq!(wheel.events(0, 0.1, 0, 1), []);
        assert_eq!(wheel.events(0, 0.1, 0, 1), []);
        assert_eq!(wheel.events(0, 0.1, 0, 1), [rel(Rel::REL_WHEEL_HI_RES, -1)]);
    }

    #[test]
    fn key_down_grabs_and_key_up_releases() {
        let (mut scroll, log) = fake();
        scroll.input(rel(Rel::REL_Y, -30), 0, 1.0);
        assert_eq!(log.try_iter().count(), 0, "not grabbed: the cursor moves");
        scroll.key(true);
        scroll.input(rel(Rel::REL_Y, -30), 0, 1.0);
        scroll.key(false);
        let up = vec![rel(Rel::REL_WHEEL_HI_RES, 120), rel(Rel::REL_WHEEL, 1)];
        let did: Vec<_> = log.try_iter().collect();
        assert_eq!(did, [Did::Grab(true), Did::Emit(up), Did::Grab(false)]);
    }

    #[test]
    fn buttons_still_held_are_released_before_the_ungrab() {
        let (mut scroll, log) = fake();
        scroll.key(true);
        scroll.input(button(KeyCode::BTN_LEFT, 1), 0, 1.0);
        scroll.input(button(KeyCode::BTN_RIGHT, 1), 0, 1.0);
        scroll.input(button(KeyCode::BTN_RIGHT, 0), 0, 1.0);
        let wheel = rel(Rel::REL_WHEEL, -1); // the M575's own wheel passes through
        scroll.input(wheel, 0, 1.0);
        scroll.key(false);
        let did: Vec<_> = log.try_iter().skip(1).collect();
        let ups = vec![button(KeyCode::BTN_LEFT, 0)];
        let passed = [
            button(KeyCode::BTN_LEFT, 1),
            button(KeyCode::BTN_RIGHT, 1),
            button(KeyCode::BTN_RIGHT, 0),
            wheel,
        ];
        let mut want: Vec<_> = passed.into_iter().map(|e| Did::Emit(vec![e])).collect();
        want.extend([Did::Emit(ups), Did::Grab(false)]);
        assert_eq!(did, want);
    }

    #[test]
    fn dropping_it_while_held_releases_buttons_then_the_grab() {
        let (mut scroll, log) = fake();
        scroll.key(true);
        scroll.input(button(KeyCode::BTN_LEFT, 1), 0, 1.0);
        drop(scroll);
        let did: Vec<_> = log.try_iter().skip(2).collect();
        let ups = vec![button(KeyCode::BTN_LEFT, 0)];
        assert_eq!(did, [Did::Emit(ups), Did::Grab(false)]);
    }

    #[test]
    fn a_reconnected_m575_is_grabbed_again_while_the_key_is_held() {
        let (mut scroll, log) = fake();
        scroll.key(true);
        scroll.input(button(KeyCode::BTN_LEFT, 1), 0, 1.0);
        scroll.m575(None);
        let ups = vec![button(KeyCode::BTN_LEFT, 0)];
        let did: Vec<_> = log.try_iter().skip(2).collect();
        assert_eq!(did, [Did::Emit(ups)], "a gone M575 is not ungrabbed");

        let (tx, again) = mpsc::channel();
        scroll.m575(Some(Box::new(Fake(tx))));
        assert_eq!(again.try_recv(), Ok(Did::Grab(true)));
    }

    #[test]
    fn without_a_virtual_device_nothing_is_grabbed() {
        let (mut scroll, log) = fake();
        scroll.out = None;
        scroll.key(true);
        assert_eq!(log.try_iter().count(), 0);
    }
}
