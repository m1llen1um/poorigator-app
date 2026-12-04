//! The Scroll tab: the key that turns the ball into a scroll wheel while held (F4), and the speed.
//! The Layout tab also picks the key by clicking.

use eframe::egui::{self, DragValue};

use super::Link;
use super::mouse_layer::{PICK_HINT, finished, key_field};
use crate::config::{SPEED, Section};
use crate::ipc::Request;

pub fn show(ui: &mut egui::Ui, link: &mut Link) {
    let idle = link.status.as_ref().and_then(|s| s.scroll_idle.clone());
    let Some(config) = &mut link.config else {
        return; // the banner says why
    };
    // Edited in place, so a drag keeps its value between frames; sent once the edit is finished.
    let s = &mut config.scroll;
    let mut done = false;
    egui::Grid::new("scroll").num_columns(2).show(ui, |ui| {
        ui.label("Scroll key");
        done |= key_field(ui, &mut s.key);
        ui.end_row();

        ui.label("Speed");
        let speed = DragValue::new(&mut s.speed).range(SPEED).speed(0.01);
        done |= finished(&ui.add(speed));
        ui.end_row();
    });
    ui.label(
        "While the scroll key is held, rolling the ball scrolls (up, down, left, right) instead of \
         moving the cursor, turned by the angle in force. Clicks still work. Speed scales how far \
         a roll scrolls.",
    );
    ui.label(PICK_HINT);
    if let Some(idle) = idle {
        ui.colored_label(ui.visuals().warn_fg_color, format!("Idle: {idle}."));
    }
    if done {
        let section = Section::Scroll(s.clone());
        link.send(&Request::SetConfig { section });
    }
}
