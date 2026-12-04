//! The Layout tab: the Voyager as Oryx draws it, following the keyboard's layer and lighting the
//! keys held down, and the place to pick the mouse layer, the mouse-layer key and the scroll key.
//!
//! The decisions (which layer shows, what a click sends, which keys carry a badge) are plain
//! methods and functions with tests; `show` only draws and wires them up.

use std::sync::mpsc::{self, Receiver};
use std::thread;

use eframe::egui::{self, Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind, Vec2};

use super::Link;
use crate::config::{self, Config, Section};
use crate::ipc::{Request, Status};
use crate::layout::{Key, Loaded};

/// Loads one revision; blocking, so it runs on its own thread. `(layout id, revision)`.
type Loader = fn(&str, &str) -> Result<Loaded, String>;

/// What a click on a key does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pick {
    Nothing,
    MouseLayerKey,
    ScrollKey,
}

/// The tab's state between frames.
pub struct State {
    loader: Loader,
    /// The `(layout id, revision)` last loaded or loading: a new pair starts a load.
    asked: Option<(String, String)>,
    loading: Option<Receiver<Result<Loaded, String>>>,
    loaded: Option<Result<Loaded, String>>,
    /// A clicked layer tab and the keyboard's layer at that moment.
    clicked: Option<(u8, Option<u8>)>,
    pick: Pick,
}

impl Default for State {
    /// Loads from Oryx through the cache folder.
    fn default() -> State {
        State::new(|id, revision| {
            let cache = crate::layout::cache_dir()?;
            crate::layout::load(&cache, id, revision, crate::layout::fetch)
        })
    }
}

impl State {
    pub fn new(loader: Loader) -> State {
        State {
            loader,
            asked: None,
            loading: None,
            loaded: None,
            clicked: None,
            pick: Pick::Nothing,
        }
    }

    /// Takes a finished load, and starts one on a thread when the daemon reports a layout or
    /// revision not asked for yet. `wake` runs when that load is done.
    fn poll(&mut self, status: Option<&Status>, wake: impl Fn() + Send + 'static) {
        if let Some(Ok(result)) = self.loading.as_ref().map(Receiver::try_recv) {
            self.loaded = Some(result);
            self.loading = None;
        }
        let Some(ids) =
            status.and_then(|s| Some((s.layout_id.clone()?, s.layout_revision.clone()?)))
        else {
            return;
        };
        if self.asked.as_ref() == Some(&ids) {
            return;
        }
        self.asked = Some(ids.clone());
        let (tx, rx) = mpsc::channel();
        let loader = self.loader;
        thread::spawn(move || {
            // Fails only when a newer revision replaced this load: its result is not wanted.
            if tx.send(loader(&ids.0, &ids.1)).is_ok() {
                wake();
            }
        });
        self.loading = Some(rx);
    }

    /// The layer to draw: the keyboard's, unless a tab was clicked since it last changed.
    fn shown(&mut self, keyboard: Option<u8>) -> u8 {
        match self.clicked {
            Some((layer, at)) if at == keyboard => layer,
            _ => {
                self.clicked = None;
                keyboard.unwrap_or(0)
            }
        }
    }

    fn click_tab(&mut self, layer: u8, keyboard: Option<u8>) {
        self.clicked = Some((layer, keyboard));
    }

    /// What a click on a key sends; a pick ends with its click.
    fn click_key(&mut self, config: &Config, key: config::Key) -> Option<Request> {
        let section = match std::mem::replace(&mut self.pick, Pick::Nothing) {
            Pick::Nothing => return None,
            Pick::MouseLayerKey => Section::MouseLayer(config::MouseLayer {
                key: Some(key),
                ..config.mouse_layer.clone()
            }),
            Pick::ScrollKey => Section::Scroll(config::Scroll {
                key: Some(key),
                ..config.scroll.clone()
            }),
        };
        Some(Request::SetConfig { section })
    }
}

fn use_as_mouse_layer(config: &Config, layer: u8) -> Request {
    let section = Section::MouseLayer(config::MouseLayer {
        layer: Some(layer),
        ..config.mouse_layer.clone()
    });
    Request::SetConfig { section }
}

/// "M" on the mouse-layer key, "S" on the scroll key, on every layer.
fn badge(config: &Config, key: &Key) -> &'static str {
    let here = Some(config::Key {
        column: key.column,
        row: key.row,
    });
    match (config.mouse_layer.key == here, config.scroll.key == here) {
        (true, true) => "M S",
        (true, false) => "M",
        (false, true) => "S",
        (false, false) => "",
    }
}

pub fn show(ui: &mut egui::Ui, link: &mut Link, state: &mut State) {
    let ctx = ui.ctx().clone();
    state.poll(link.status.as_ref(), move || ctx.request_repaint());
    let keyboard = link.status.as_ref().and_then(|s| s.layer);
    let shown = state.shown(keyboard);
    let warn = ui.visuals().warn_fg_color;

    if state.loading.is_some() {
        ui.label("Loading the layout from Oryx...");
    }
    let loaded = match &state.loaded {
        Some(Ok(loaded)) => loaded,
        Some(Err(problem)) => {
            ui.colored_label(warn, problem);
            if ui.button("Try again").clicked() {
                state.asked = None;
            }
            return;
        }
        None => {
            if state.loading.is_none() {
                ui.label("The layout shows once the daemon reports the Voyager's layout.");
            }
            return;
        }
    };
    let layout = &loaded.layout;
    if let Some(notice) = &loaded.notice {
        ui.colored_label(warn, notice);
    }
    ui.label(format!("{}, revision {}", layout.title, layout.revision));

    let mouse_layer = link.config.as_ref().and_then(|c| c.mouse_layer.layer);
    let mut clicked_tab = None;
    ui.horizontal_wrapped(|ui| {
        for layer in &layout.layers {
            let mut text = match layer.title.as_str() {
                "" => format!("Layer {}", layer.index),
                title => title.to_string(),
            };
            if mouse_layer == Some(layer.index) {
                text.push_str("  M");
            }
            if ui.selectable_label(layer.index == shown, text).clicked() {
                clicked_tab = Some(layer.index);
            }
        }
    });
    let Some(layer) = layout.layers.iter().find(|l| l.index == shown) else {
        ui.label(format!("Layer {shown} is not in this layout."));
        return;
    };

    ui.add_enabled_ui(link.config.is_some(), |ui| {
        ui.horizontal(|ui| {
            if ui.button("Use as mouse layer").clicked()
                && let Some(config) = &link.config
            {
                link.send(&use_as_mouse_layer(config, shown));
            }
            for (pick, text) in [
                (Pick::MouseLayerKey, "Pick mouse-layer key"),
                (Pick::ScrollKey, "Pick scroll key"),
            ] {
                if ui.selectable_label(state.pick == pick, text).clicked() {
                    state.pick = if state.pick == pick {
                        Pick::Nothing
                    } else {
                        pick
                    };
                }
            }
            if state.pick != Pick::Nothing {
                ui.label("Click a key.");
            }
        });
    });

    // The keyboard: every key 1 by 1 unit at its top-left corner, a strip of the layer's color on top.
    let (w, h) = layer.keys.iter().fold((0.0f32, 0.0f32), |(w, h), k| {
        (w.max(k.x + k.w), h.max(k.y + k.h))
    });
    let strip = 6.0;
    let unit = (ui.available_width() / w)
        .min((ui.available_height() - strip - 24.0) / h)
        .clamp(16.0, 72.0);
    let (response, painter) =
        ui.allocate_painter(Vec2::new(w * unit, h * unit + strip), Sense::click());
    let origin = response.rect.min + Vec2::new(0.0, strip);
    let visuals = ui.visuals();
    if let Some(color) = layer
        .color
        .as_deref()
        .and_then(|c| Color32::from_hex(c).ok())
    {
        let top = Rect::from_min_size(response.rect.min, Vec2::new(w * unit, strip / 2.0));
        painter.rect_filled(top, 2.0, color);
    }
    let pointer = response.hover_pos();
    let mut clicked_key = None;
    for key in &layer.keys {
        let rect = Rect::from_min_size(
            origin + Vec2::new(key.x, key.y) * unit,
            Vec2::new(key.w, key.h) * unit,
        )
        .shrink(unit * 0.05);
        let here = config::Key {
            column: key.column,
            row: key.row,
        };
        let held = link.pressed.contains(&here);
        let fill = match key.color.as_deref().and_then(|c| Color32::from_hex(c).ok()) {
            _ if held => visuals.selection.bg_fill,
            Some(color) => color,
            None => visuals.widgets.inactive.bg_fill,
        };
        let ink = if fill.intensity() > 0.5 {
            Color32::BLACK
        } else {
            Color32::WHITE
        };
        let hovered = pointer.is_some_and(|p| rect.contains(p));
        let stroke = if held || (hovered && state.pick != Pick::Nothing) {
            Stroke::new(3.0, visuals.strong_text_color())
        } else {
            visuals.widgets.inactive.bg_stroke
        };
        painter.rect(rect, unit * 0.12, fill, stroke, StrokeKind::Inside);
        let text = painter.layout(
            key.label.clone(),
            FontId::proportional(unit * 0.26),
            ink,
            rect.width() - 4.0,
        );
        let at = rect.center() - text.size() / 2.0;
        painter.with_clip_rect(rect).galley(at, text, ink);
        if let Some(config) = &link.config {
            let badge = badge(config, key);
            let corner = rect.right_top() + Vec2::new(-3.0, 2.0);
            let font = FontId::monospace(unit * 0.2);
            painter.text(corner, Align2::RIGHT_TOP, badge, font, ink);
        }
        if response.clicked() && hovered {
            clicked_key = Some(here);
        }
    }
    ui.label("M: mouse layer and mouse-layer key. S: scroll key.");

    if let Some(layer) = clicked_tab {
        state.click_tab(layer, keyboard);
    }
    if let Some(key) = clicked_key
        && let Some(config) = &link.config
        && let Some(request) = state.click_key(config, key)
    {
        link.send(&request);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::config::{MouseLayer, Scroll, Section};
    use crate::layout::{Loaded, parse};

    const FIXTURE: &str = include_str!("../../tests/fixtures/oryx-layout.json");

    fn at(column: u8, row: u8) -> config::Key {
        config::Key { column, row }
    }

    fn state() -> State {
        State::new(|_, _| unreachable!("no load in this test"))
    }

    #[test]
    fn shows_the_keyboards_layer_and_holds_a_clicked_tab_until_the_keyboard_changes_layer() {
        let mut state = state();
        assert_eq!(state.shown(None), 0);
        assert_eq!(state.shown(Some(0)), 0);
        state.click_tab(2, Some(0));
        assert_eq!(state.shown(Some(0)), 2);
        assert_eq!(state.shown(Some(1)), 1);
        assert_eq!(
            state.shown(Some(0)),
            0,
            "the click is forgotten once the layer changed"
        );
    }

    #[test]
    fn a_click_on_a_key_sets_the_picked_key_once_and_keeps_the_rest_of_the_section() {
        let config = Config {
            mouse_layer: MouseLayer {
                delay_ms: 400,
                layer: Some(3),
                ..MouseLayer::default()
            },
            scroll: Scroll {
                speed: 2.5,
                key: None,
            },
            ..Config::default()
        };
        let mut state = state();
        assert_eq!(state.click_key(&config, at(1, 2)), None, "not picking");

        state.pick = Pick::ScrollKey;
        let scroll = Scroll {
            speed: 2.5,
            key: Some(at(4, 4)),
        };
        assert_eq!(
            state.click_key(&config, at(4, 4)),
            Some(Request::SetConfig {
                section: Section::Scroll(scroll)
            })
        );
        assert_eq!(state.pick, Pick::Nothing);
        assert_eq!(state.click_key(&config, at(5, 5)), None, "picking ended");

        state.pick = Pick::MouseLayerKey;
        let mouse_layer = MouseLayer {
            key: Some(at(0, 1)),
            ..config.mouse_layer.clone()
        };
        assert_eq!(
            state.click_key(&config, at(0, 1)),
            Some(Request::SetConfig {
                section: Section::MouseLayer(mouse_layer)
            })
        );
    }

    #[test]
    fn use_as_mouse_layer_sets_the_shown_layer() {
        let mut state = state();
        let config = Config::default();
        let request = use_as_mouse_layer(&config, state.shown(Some(3)));
        let mouse_layer = MouseLayer {
            layer: Some(3),
            ..config.mouse_layer
        };
        assert_eq!(
            request,
            Request::SetConfig {
                section: Section::MouseLayer(mouse_layer)
            }
        );
    }

    #[test]
    fn picked_keys_carry_a_badge_on_every_layer() {
        let layout = parse(FIXTURE).unwrap();
        let config = Config {
            mouse_layer: MouseLayer {
                key: Some(at(1, 0)),
                ..MouseLayer::default()
            },
            scroll: Scroll {
                key: Some(at(4, 4)),
                ..Scroll::default()
            },
            ..Config::default()
        };
        for layer in &layout.layers {
            let badges: Vec<_> = layer
                .keys
                .iter()
                .map(|k| ((k.column, k.row), badge(&config, k)))
                .filter(|(_, b)| !b.is_empty())
                .collect();
            assert_eq!(badges, [((1, 0), "M"), ((4, 4), "S")]);
        }
        let both = Config {
            scroll: Scroll {
                key: Some(at(1, 0)),
                ..Scroll::default()
            },
            ..config
        };
        let key = layout.layers[0]
            .keys
            .iter()
            .find(|k| (k.column, k.row) == (1, 0));
        assert_eq!(badge(&both, key.unwrap()), "M S");
    }

    static LOADS: AtomicUsize = AtomicUsize::new(0);

    #[test]
    fn loads_each_reported_revision_once_off_the_ui_thread() {
        let mut state = State::new(|id, revision| {
            LOADS.fetch_add(1, Ordering::SeqCst);
            assert_eq!(id, "E5AmY");
            Ok(Loaded {
                layout: parse(FIXTURE)?,
                notice: Some(format!("revision {revision} may be old")),
            })
        });
        let status = |revision: &str| Status {
            layout_id: Some("E5AmY".into()),
            layout_revision: Some(revision.into()),
            ..Status::default()
        };
        let wait = |state: &mut State, status: &Status| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while state.loading.is_some() || state.loaded.is_none() {
                assert!(Instant::now() < deadline, "the load never finished");
                thread::sleep(Duration::from_millis(10));
                state.poll(Some(status), || {});
            }
        };

        state.poll(None, || {});
        assert!(state.loading.is_none(), "nothing reported, nothing loaded");
        let first = status("B495Jd");
        state.poll(Some(&first), || {});
        wait(&mut state, &first);
        let notice = state
            .loaded
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .notice
            .clone();
        assert_eq!(notice.as_deref(), Some("revision B495Jd may be old"));
        state.poll(Some(&first), || {});
        assert!(state.loading.is_none());
        assert_eq!(LOADS.load(Ordering::SeqCst), 1);

        let second = status("NewRev");
        state.poll(Some(&second), || {});
        assert!(state.loading.is_some(), "a new revision starts a load");
        wait(&mut state, &second);
        assert_eq!(LOADS.load(Ordering::SeqCst), 2);
    }
}
