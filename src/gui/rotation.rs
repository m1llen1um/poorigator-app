//! The Rotation tab: a top-down M575 turned by the angle in force, turned by dragging around the
//! ball or by typing degrees, and the two profiles.
//!
//! The decisions (pointer to angle, which request goes out, when the wheel note shows) are pure
//! functions; `show` only reads the widgets and draws.

use std::f32::consts::TAU;

use eframe::egui::{self, Align2, FontId, Pos2, Sense, Stroke, Vec2, emath::Rot2};

use super::Link;
use crate::ipc::{Profile, Request};
use crate::rotation::wrap;

/// Pointer positions closer than this to the ball's centre are ignored: the angle jumps there.
const DEAD_ZONE: f32 = 8.0;

/// What the owner did on the tab in one frame.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Input {
    /// Dragged around the ball or typed a value, in degrees.
    Turn(i32),
    Save,
    Revert,
    Pick(Profile),
}

/// The angle of `pointer` around `center`: whole degrees clockwise from straight up, 0-359.
/// `None` too close to the centre.
fn angle_at(center: Pos2, pointer: Pos2) -> Option<i32> {
    let v = pointer - center;
    (v.length() >= DEAD_ZONE).then(|| wrap(v.x.atan2(-v.y).to_degrees().round() as i32))
}

/// libinput turns the scroll wheel the other way between 160 and 220 degrees.
fn wheel_flipped(degrees: i32) -> bool {
    (160..=220).contains(&degrees)
}

/// The request an input sends. `shown` is the angle on the dial: turning to it again sends
/// nothing, so a drag sends one `set_angle` per whole degree.
fn request(input: Input, active: Profile, shown: i32) -> Option<Request> {
    match input {
        Input::Turn(degrees) if wrap(degrees) == shown => None,
        Input::Turn(degrees) => Some(Request::SetAngle {
            degrees: wrap(degrees),
            preview: true,
        }),
        Input::Save => Some(Request::SaveProfile {
            name: active,
            degrees: shown,
        }),
        Input::Revert => Some(Request::SelectProfile { name: active }),
        Input::Pick(name) => Some(Request::SelectProfile { name }),
    }
}

fn title(profile: Profile) -> &'static str {
    match profile {
        Profile::Regular => "Regular",
        Profile::VoyagerMount => "Voyager mount",
    }
}

pub fn show(ui: &mut egui::Ui, link: &mut Link) {
    let (Some(status), Some(config)) = (&link.status, &link.config) else {
        ui.label("Waiting for the daemon.");
        return;
    };
    let active = status.active_profile;
    let profiles = config.profiles.clone();
    let saved = profiles.get(active);
    let problem = status.rotation_problem.clone();
    let drag_id = ui.scope_id().with("rotation-drag");
    // The angle under the pointer while dragging, so the dial never waits for the daemon's reply.
    let dragging = ui.data(|d| d.get_temp::<i32>(drag_id));
    let shown = dragging.or(status.angle).unwrap_or(saved);
    let mut input = None;

    ui.horizontal(|ui| {
        for name in [Profile::Regular, Profile::VoyagerMount] {
            let text = format!("{} ({}°)", title(name), profiles.get(name));
            if ui.selectable_label(name == active, text).clicked() {
                input = Some(Input::Pick(name));
            }
        }
    });

    let side = 300.0;
    let (dial, painter) = ui.allocate_painter(Vec2::splat(side), Sense::drag());
    let ball = dial.rect.center();
    let pointed = dial
        .interact_pointer_pos()
        .and_then(|p| angle_at(ball, p))
        .filter(|_| dial.dragged());
    if let Some(degrees) = pointed {
        input = Some(Input::Turn(degrees));
    }
    if dial.drag_stopped() {
        ui.data_mut(|d| d.remove::<i32>(drag_id));
    }
    draw(&painter, ball, side / 2.7, shown, ui.visuals());

    ui.horizontal(|ui| {
        ui.label("Angle");
        let mut typed = shown;
        let field = egui::DragValue::new(&mut typed)
            .suffix("°")
            .update_while_editing(false);
        if ui.add(field).changed() {
            input = Some(Input::Turn(typed));
        }
    });
    let warn = ui.visuals().warn_fg_color;
    if wheel_flipped(shown) {
        ui.colored_label(
            warn,
            "Between 160 and 220 degrees the scroll wheel turns the other way (libinput).",
        );
    }
    if let Some(problem) = problem {
        ui.colored_label(warn, problem);
    }

    ui.horizontal(|ui| {
        let unsaved = shown != saved;
        let save = egui::Button::new(format!("Save to {}", title(active)));
        if ui.add_enabled(unsaved, save).clicked() {
            input = Some(Input::Save);
        }
        if ui
            .add_enabled(unsaved, egui::Button::new("Revert"))
            .clicked()
        {
            input = Some(Input::Revert);
        }
    });

    if let Some(request) = input.and_then(|input| request(input, active, shown)) {
        link.send(&request);
    }
    if let Some(degrees) = pointed {
        ui.data_mut(|d| d.insert_temp(drag_id, degrees));
    }
}

/// A top-down M575 turned clockwise by `degrees` around its ball, with an arrow marked N on the
/// ball. `r` is the scale: the drawing reaches about 1.3 `r` from the ball.
fn draw(painter: &egui::Painter, ball: Pos2, r: f32, degrees: i32, visuals: &egui::Visuals) {
    let turn = Rot2::from_angle((degrees as f32).to_radians());
    let at = |x: f32, y: f32| ball + turn * Vec2::new(x, y) * r;
    let line = Stroke::new(2.0, visuals.text_color());
    // The body: an oval to the right of the thumb ball, front up.
    let body = (0..48)
        .map(|i| {
            let t = i as f32 / 48.0 * TAU;
            at(0.35 + 0.8 * t.cos(), 0.1 + 1.05 * t.sin())
        })
        .collect();
    painter.add(egui::Shape::closed_line(body, line));
    // The split between the two buttons at the front.
    painter.line_segment([at(0.6, -0.89), at(0.6, -0.35)], line);
    painter.circle_stroke(ball, 0.35 * r, line);
    let accent = visuals.selection.bg_fill;
    painter.arrow(ball, at(0.0, -0.75) - ball, Stroke::new(3.0, accent));
    painter.text(
        at(0.0, -1.1),
        Align2::CENTER_CENTER,
        "N",
        FontId::proportional(18.0),
        accent,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const C: Pos2 = Pos2::new(100.0, 100.0);

    fn at_degrees(degrees: f32) -> Pos2 {
        let a = degrees.to_radians();
        C + 50.0 * Vec2::new(a.sin(), -a.cos())
    }

    #[test]
    fn pointer_around_the_ball_is_whole_degrees_clockwise_from_up() {
        assert_eq!(angle_at(C, Pos2::new(100.0, 40.0)), Some(0));
        assert_eq!(angle_at(C, Pos2::new(160.0, 100.0)), Some(90));
        assert_eq!(angle_at(C, Pos2::new(100.0, 160.0)), Some(180));
        assert_eq!(angle_at(C, Pos2::new(40.0, 100.0)), Some(270));
        assert_eq!(angle_at(C, at_degrees(35.4)), Some(35));
        assert_eq!(angle_at(C, at_degrees(35.6)), Some(36));
        assert_eq!(angle_at(C, at_degrees(359.7)), Some(0));
    }

    #[test]
    fn pointer_on_the_ball_centre_is_ignored() {
        assert_eq!(angle_at(C, C), None);
        assert_eq!(angle_at(C, Pos2::new(103.0, 97.0)), None);
    }

    #[test]
    fn a_drag_sends_one_preview_per_whole_degree() {
        let mut shown = 0;
        let mut sent = vec![];
        for degrees in [34.6, 34.8, 35.2, 35.4, 35.6, 36.1] {
            let turned = angle_at(C, at_degrees(degrees)).unwrap();
            sent.extend(request(Input::Turn(turned), Profile::Regular, shown));
            shown = turned;
        }
        let preview = |degrees| Request::SetAngle {
            degrees,
            preview: true,
        };
        assert_eq!(sent, [preview(35), preview(36)]);
    }

    #[test]
    fn a_typed_angle_is_previewed_wrapped() {
        let previewed = |typed| request(Input::Turn(typed), Profile::Regular, 0);
        assert_eq!(
            previewed(190),
            Some(Request::SetAngle {
                degrees: 190,
                preview: true
            })
        );
        assert_eq!(
            previewed(400),
            Some(Request::SetAngle {
                degrees: 40,
                preview: true
            })
        );
        assert_eq!(previewed(360), None);
    }

    #[test]
    fn the_wheel_note_shows_between_160_and_220() {
        assert!(wheel_flipped(190));
        assert!(!wheel_flipped(150));
        assert!(wheel_flipped(160) && wheel_flipped(220));
        assert!(!wheel_flipped(159) && !wheel_flipped(221));
    }

    #[test]
    fn save_stores_the_shown_angle_into_the_active_profile() {
        assert_eq!(
            request(Input::Save, Profile::VoyagerMount, 35),
            Some(Request::SaveProfile {
                name: Profile::VoyagerMount,
                degrees: 35
            })
        );
    }

    #[test]
    fn revert_selects_the_active_profile_again() {
        assert_eq!(
            request(Input::Revert, Profile::VoyagerMount, 50),
            Some(Request::SelectProfile {
                name: Profile::VoyagerMount
            })
        );
    }

    #[test]
    fn a_profile_button_selects_that_profile() {
        assert_eq!(
            request(Input::Pick(Profile::Regular), Profile::VoyagerMount, 50),
            Some(Request::SelectProfile {
                name: Profile::Regular
            })
        );
    }
}
