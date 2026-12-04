//! The Mouse layer tab: the settings of the ball's mouse layer (F3). Card 14 adds picking the
//! layer and the key on the layout.

use eframe::egui::{self, DragValue, Response};

use super::Link;
use crate::config::{Key, Section};
use crate::ipc::Request;

pub fn show(ui: &mut egui::Ui, link: &mut Link) {
    let idle = link
        .status
        .as_ref()
        .and_then(|s| s.mouse_layer_idle.clone());
    let Some(config) = &mut link.config else {
        return; // the banner says why
    };
    // Edited in place, so a drag keeps its value between frames; sent once the edit is finished.
    let s = &mut config.mouse_layer;
    let mut done = false;
    egui::Grid::new("mouse_layer")
        .num_columns(2)
        .show(ui, |ui| {
            ui.label("Mouse layer");
            ui.horizontal(|ui| {
                let (mut on, mut layer) = (s.layer.is_some(), s.layer.unwrap_or(0));
                done |= finished(&ui.checkbox(&mut on, "on"));
                done |= finished(&ui.add_enabled(on, DragValue::new(&mut layer).range(0..=31)));
                s.layer = on.then_some(layer);
            });
            ui.end_row();

            ui.label("Hold key");
            ui.horizontal(|ui| {
                let mut on = s.key.is_some();
                let Key {
                    mut column,
                    mut row,
                } = s.key.unwrap_or(Key { column: 0, row: 0 });
                done |= finished(&ui.checkbox(&mut on, "on"));
                ui.label("column");
                done |= finished(&ui.add_enabled(on, DragValue::new(&mut column)));
                ui.label("row");
                done |= finished(&ui.add_enabled(on, DragValue::new(&mut row)));
                s.key = on.then_some(Key { column, row });
            });
            ui.end_row();

            ui.label("Delay");
            let delay = DragValue::new(&mut s.delay_ms)
                .range(0..=5000)
                .suffix(" ms");
            done |= finished(&ui.add(delay));
            ui.end_row();

            ui.label("Threshold");
            let threshold = DragValue::new(&mut s.threshold).range(0..=1000);
            done |= finished(&ui.add(threshold));
            ui.end_row();
        });
    ui.label(
        "Moving the ball switches the Voyager to the mouse layer. It switches back once the ball \
         has been still for the delay, unless the hold key is down. The threshold is how far the \
         ball must move (in its own counts, within 100 ms) before the layer switches.",
    );
    if let Some(idle) = idle {
        ui.colored_label(ui.visuals().warn_fg_color, format!("Idle: {idle}."));
    }
    if done {
        let section = Section::MouseLayer(s.clone());
        link.send(&Request::SetConfig { section });
    }
}

/// A click, the end of a drag, or leaving a typed field: not every frame of a drag.
fn finished(response: &Response) -> bool {
    response.drag_stopped()
        || response.lost_focus()
        || (response.changed() && !response.dragged() && !response.has_focus())
}
