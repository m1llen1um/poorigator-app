//! The mouse layer's state machine (F3). Pure: the core feeds it ball motion, the Voyager's key and
//! layer events and the time, and sends every layer it returns as `CMD_SET_LAYER [1, n]`, which the
//! firmware runs as `layer_move(n)`: that layer on, every other layer off (SPEC S1).

use std::time::{Duration, Instant};

use crate::config::{self, Key};

/// Ball movement must pass the threshold within this time to switch the layer (card 11).
pub const WINDOW: Duration = Duration::from_millis(100);

pub struct MouseLayer {
    settings: config::MouseLayer,
    /// The Voyager's layer: the last one it reported, or the last one sent. `None` until it
    /// reports one, which the firmware does once paired; it acts on `CMD_SET_LAYER` only then.
    current: Option<u8>,
    key_down: bool,
    /// The ball moved while the key held the mouse layer on.
    moused: bool,
    active: Option<Active>,
    /// The key went up after mousing: the keyboard's drop of the layer before this is re-applied.
    rearm_until: Option<Instant>,
    /// Movement adding up in the current window: its start and net x, y.
    window: Option<(Instant, i64, i64)>,
}

/// The daemon switched to the mouse layer (or re-applied it).
struct Active {
    return_to: u8,
    /// When to switch back; `None` while the held key keeps the layer.
    deadline: Option<Instant>,
}

impl MouseLayer {
    pub fn new(settings: config::MouseLayer) -> Self {
        MouseLayer {
            settings,
            current: None,
            key_down: false,
            moused: false,
            active: None,
            rearm_until: None,
            window: None,
        }
    }

    /// New settings (`set_config`); an active state still switches back. A held key that stops
    /// being the hold key counts as released: its release would never be seen, and the layer would
    /// stay on for good.
    pub fn set(&mut self, now: Instant, settings: config::MouseLayer) {
        if let Some(old) = self.settings.key.filter(|_| self.key_down)
            && settings.key != Some(old)
        {
            self.key(now, old, false);
        }
        self.settings = settings;
    }

    /// Ball movement in device counts.
    pub fn motion(&mut self, now: Instant, dx: i32, dy: i32) -> Option<u8> {
        let mouse = self.settings.layer?;
        let from = self.current?;
        let deadline = Some(now + self.delay());
        if let Some(active) = &mut self.active {
            active.deadline = deadline;
            return None;
        }
        // Net movement per axis, as QMK's auto mouse layer counts it: a jiggle adds up to nothing.
        let (start, x, y) = match self.window {
            Some((start, x, y)) if now.duration_since(start) <= WINDOW => (start, x, y),
            _ => (now, 0, 0),
        };
        let (x, y) = (x + i64::from(dx), y + i64::from(dy));
        let threshold = i64::from(self.settings.threshold);
        if x.abs() <= threshold && y.abs() <= threshold {
            self.window = Some((start, x, y));
            return None;
        }
        self.window = None;
        if from == mouse {
            self.moused = true; // the key (or the user) has it on already
            return None;
        }
        self.switch(now, from, mouse)
    }

    /// A Voyager key; only the mouse-layer key matters.
    pub fn key(&mut self, now: Instant, key: Key, pressed: bool) {
        if self.settings.key != Some(key) {
            return;
        }
        self.key_down = pressed;
        if !pressed && (self.moused || self.active.is_some()) {
            // The keyboard drops the layer by itself (approach A): re-apply it for the delay.
            self.rearm_until = Some(now + self.delay());
            if let Some(active) = &mut self.active {
                active.deadline = self.rearm_until;
            }
        }
        self.moused = false;
    }

    /// The Voyager reported a layer.
    pub fn layer(&mut self, now: Instant, index: u8) -> Option<u8> {
        // The firmware reports changes only, so the current layer again is our own command's echo.
        if self.current.replace(index) == Some(index) {
            return None;
        }
        let mouse = self.settings.layer?;
        if index == mouse {
            return None;
        }
        if self.rearm_until.take().is_some_and(|until| now < until) {
            let return_to = self.active.as_ref().map_or(index, |a| a.return_to);
            return self.switch(now, return_to, mouse);
        }
        self.active = None; // the user's own layer change wins
        None
    }

    /// Call when the deadline has passed; it is harmless before.
    pub fn tick(&mut self, now: Instant) -> Option<u8> {
        let active = self.active.as_mut()?;
        if active.deadline.is_none_or(|deadline| now < deadline) {
            return None;
        }
        if self.key_down {
            active.deadline = None; // the key's release re-applies the layer
            return None;
        }
        let back = active.return_to;
        self.active = None;
        self.rearm_until = None;
        self.current = Some(back);
        Some(back)
    }

    /// When `tick` has something to do.
    pub fn deadline(&self) -> Option<Instant> {
        self.active.as_ref().and_then(|a| a.deadline)
    }

    /// The daemon stops: the layer to send so the Voyager is left as it is without the daemon. Only
    /// a mouse layer the daemon holds on goes back; a held hold key drops it on its release.
    pub fn stop(&self) -> Option<u8> {
        let active = self.active.as_ref().filter(|_| !self.key_down)?;
        Some(active.return_to)
    }

    /// The Voyager went away: forget everything, send nothing.
    pub fn reset(&mut self) {
        *self = MouseLayer::new(self.settings.clone());
    }

    fn switch(&mut self, now: Instant, return_to: u8, mouse: u8) -> Option<u8> {
        self.active = Some(Active {
            return_to,
            deadline: Some(now + self.delay()),
        });
        self.current = Some(mouse);
        Some(mouse)
    }

    fn delay(&self) -> Duration {
        Duration::from_millis(self.settings.delay_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: Key = Key { column: 6, row: 3 };

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Mouse layer 3, the hold key at `KEY`, 650 ms, threshold 10; the Voyager reported `on`.
    fn machine(on: u8) -> (MouseLayer, Instant) {
        let mut machine = MouseLayer::new(config::MouseLayer {
            delay_ms: 650,
            threshold: 10,
            layer: Some(3),
            key: Some(KEY),
        });
        let t0 = Instant::now();
        assert_eq!(machine.layer(t0, on), None);
        (machine, t0)
    }

    /// Moved past the threshold on layer 0 at `t0`: layer 3 was sent.
    fn active() -> (MouseLayer, Instant) {
        let (mut machine, t0) = machine(0);
        assert_eq!(machine.motion(t0, 11, 0), Some(3));
        (machine, t0)
    }

    #[test]
    fn movement_past_the_threshold_switches_to_the_mouse_layer() {
        let (mut machine, t0) = machine(0);
        assert_eq!(machine.motion(t0, 6, 0), None);
        assert_eq!(machine.motion(t0 + ms(50), 5, 0), Some(3));
    }

    #[test]
    fn movement_below_the_threshold_sends_nothing() {
        let (mut machine, t0) = machine(0);
        assert_eq!(machine.motion(t0, 10, -10), None, "not past 10");
        assert_eq!(machine.motion(t0 + ms(10), -10, 10), None, "back and forth");
        assert_eq!(machine.motion(t0 + ms(200), 6, 0), None);
        assert_eq!(
            machine.motion(t0 + ms(301), 6, 0),
            None,
            "more than 100 ms apart"
        );
        assert_eq!(machine.tick(t0 + ms(2000)), None);
    }

    #[test]
    fn stillness_for_the_delay_switches_back() {
        let (mut machine, t0) = active();
        assert_eq!(machine.deadline(), Some(t0 + ms(650)));
        assert_eq!(machine.tick(t0 + ms(649)), None);
        assert_eq!(machine.tick(t0 + ms(650)), Some(0));
        assert_eq!(machine.deadline(), None);
    }

    #[test]
    fn every_movement_restarts_the_delay() {
        let (mut machine, t0) = active();
        for step in 1..=6 {
            let now = t0 + ms(300 * step);
            assert_eq!(machine.tick(now), None);
            assert_eq!(machine.motion(now, 1, 0), None);
        }
        let last = t0 + ms(1800);
        assert_eq!(machine.tick(last + ms(649)), None);
        assert_eq!(machine.tick(last + ms(650)), Some(0));
    }

    #[test]
    fn held_key_keeps_the_mouse_layer_after_the_delay() {
        let (mut machine, t0) = active();
        machine.key(t0 + ms(100), KEY, true);
        assert_eq!(machine.tick(t0 + ms(650)), None);
        assert_eq!(machine.tick(t0 + ms(5000)), None);
    }

    #[test]
    fn release_after_mousing_keeps_the_layer_for_the_delay() {
        let (mut machine, t0) = machine(0);
        machine.key(t0, KEY, true);
        assert_eq!(machine.layer(t0, 3), None, "the keyboard turns it on");
        assert_eq!(machine.motion(t0 + ms(100), 11, 0), None, "already on");
        let up = t0 + ms(1000);
        machine.key(up, KEY, false);
        assert_eq!(machine.layer(up, 0), Some(3), "the keyboard dropped it");
        assert_eq!(machine.tick(up + ms(649)), None);
        assert_eq!(machine.tick(up + ms(650)), Some(0));
    }

    #[test]
    fn a_held_key_that_stops_being_the_hold_key_no_longer_keeps_the_layer() {
        let (mut machine, t0) = active();
        machine.key(t0 + ms(100), KEY, true);
        assert_eq!(machine.tick(t0 + ms(650)), None, "held");
        let other = Some(Key { column: 0, row: 0 });
        let settings = config::MouseLayer {
            key: other,
            ..machine.settings.clone()
        };
        machine.set(t0 + ms(1000), settings);
        assert_eq!(machine.tick(t0 + ms(1649)), None);
        assert_eq!(machine.tick(t0 + ms(1650)), Some(0));
    }

    #[test]
    fn release_without_mousing_sends_nothing() {
        let (mut machine, t0) = machine(0);
        machine.key(t0, KEY, true);
        assert_eq!(machine.layer(t0, 3), None);
        machine.key(t0 + ms(500), KEY, false);
        assert_eq!(machine.layer(t0 + ms(500), 0), None);
        assert_eq!(machine.deadline(), None);
    }

    #[test]
    fn users_own_layer_change_ends_the_mouse_layer_without_switching_back() {
        let (mut machine, t0) = active();
        assert_eq!(machine.layer(t0 + ms(100), 5), None);
        assert_eq!(machine.deadline(), None);
        assert_eq!(machine.tick(t0 + ms(5000)), None);
    }

    #[test]
    fn own_layer_changes_are_not_taken_for_the_users() {
        let (mut machine, t0) = active();
        assert_eq!(machine.layer(t0 + ms(40), 3), None, "echo of [1, 3]");
        assert_eq!(machine.tick(t0 + ms(650)), Some(0));
        assert_eq!(machine.layer(t0 + ms(690), 0), None, "echo of [1, 0]");
        assert_eq!(machine.motion(t0 + ms(700), 11, 0), Some(3), "idle again");
    }

    #[test]
    fn key_pressed_while_active_returns_to_the_first_layer() {
        let (mut machine, t0) = machine(2);
        assert_eq!(machine.motion(t0, 0, -11), Some(3));
        machine.key(t0 + ms(100), KEY, true);
        machine.key(t0 + ms(900), KEY, false);
        let drop = t0 + ms(910);
        assert_eq!(machine.layer(drop, 0), Some(3));
        assert_eq!(machine.tick(drop + ms(650)), Some(2));
    }

    #[test]
    fn a_disconnected_voyager_leaves_the_machine_idle() {
        let (mut machine, t0) = active();
        machine.reset();
        assert_eq!(machine.deadline(), None);
        assert_eq!(machine.tick(t0 + ms(650)), None);
        assert_eq!(
            machine.motion(t0 + ms(700), 50, 0),
            None,
            "no layer known yet"
        );
    }

    #[test]
    fn a_stop_with_the_mouse_layer_on_switches_back() {
        let (switched, _) = active();
        assert_eq!(switched.stop(), Some(0), "switched on by the ball");
        let (mut reapplied, t0) = machine(2);
        reapplied.key(t0, KEY, true);
        assert_eq!(reapplied.layer(t0, 3), None);
        assert_eq!(reapplied.motion(t0 + ms(100), 11, 0), None);
        reapplied.key(t0 + ms(1000), KEY, false);
        assert_eq!(reapplied.layer(t0 + ms(1000), 2), Some(3));
        assert_eq!(reapplied.stop(), Some(2), "re-applied after the release");
    }

    #[test]
    fn a_stop_with_the_hold_key_down_sends_nothing() {
        let (mut machine, t0) = active();
        machine.key(t0 + ms(100), KEY, true);
        assert_eq!(machine.stop(), None);
    }

    #[test]
    fn a_stop_when_idle_sends_nothing() {
        let (idle, _) = machine(0);
        assert_eq!(idle.stop(), None);
        let (mut back, t0) = active();
        assert_eq!(back.tick(t0 + ms(650)), Some(0));
        assert_eq!(back.stop(), None, "already switched back");
    }

    #[test]
    fn without_a_mouse_layer_nothing_happens() {
        let (mut machine, t0) = machine(0);
        machine.settings.layer = None;
        assert_eq!(machine.motion(t0, 50, 0), None);
    }
}
