//! The layout the Voyager runs: fetched from Oryx's public GraphQL, cached on disk, and turned
//! into a model the viewer draws. Blocking: call [`load`] from a thread, never from the UI.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

/// A layout revision as the viewer draws it.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub title: String,
    pub revision: String,
    pub layers: Vec<Layer>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    /// Oryx's `position`: the QMK layer number the Voyager reports and takes.
    pub index: u8,
    pub title: String,
    pub color: Option<String>,
    /// 52 keys in Oryx key order.
    pub keys: Vec<Key>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Key {
    pub label: String,
    /// `glowColor`, else the layer's color, as Oryx writes it.
    pub color: Option<String>,
    /// Matrix position, the same pair a `zapp-core` key event carries.
    pub column: u8,
    pub row: u8,
    /// Top-left corner and size in key units (no rotation in the source).
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// A loaded layout, with a notice when it may not be the revision the Voyager runs.
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    pub layout: Layout,
    pub notice: Option<String>,
}

/// `$XDG_CACHE_HOME/poorigator/layouts`, or `~/.cache/poorigator/layouts`.
pub fn cache_dir() -> Result<PathBuf, String> {
    let base = match env::var_os("XDG_CACHE_HOME").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(env::var_os("HOME").ok_or("neither XDG_CACHE_HOME nor HOME is set")?)
            .join(".cache"),
    };
    Ok(base.join("poorigator").join("layouts"))
}

/// The layout for the ids the daemon reports. A cached revision is used as is; any other is
/// fetched (`fetch(layout_id, revision)` returns Oryx's answer) and cached. When the fetch fails,
/// the newest cached revision of the layout is used with a notice. Usual call:
/// `load(&cache_dir()?, id, revision, fetch)`.
pub fn load(
    cache: &Path,
    layout_id: &str,
    revision: &str,
    fetch: impl FnOnce(&str, &str) -> Result<String, String>,
) -> Result<Loaded, String> {
    // The ids come from the keyboard and become a path and part of the query.
    for id in [layout_id, revision] {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(format!("unexpected layout id from the Voyager: {id:?}"));
        }
    }
    let dir = cache.join(layout_id);
    let file = dir.join(format!("{revision}.json"));
    if let Ok(text) = fs::read_to_string(&file) {
        return parse(&text).map(|layout| Loaded {
            layout,
            notice: None,
        });
    }
    match fetch(layout_id, revision) {
        Ok(text) => {
            let layout = parse(&text)?;
            if let Err(e) = write(&file, &text) {
                eprintln!("cannot cache the layout in {}: {e}", file.display());
            }
            Ok(Loaded {
                layout,
                notice: None,
            })
        }
        Err(e) => {
            let newest = newest_json(&dir)
                .ok_or_else(|| format!("cannot reach Oryx ({e}) and nothing is cached"))?;
            let layout = parse(&fs::read_to_string(&newest).map_err(|e| e.to_string())?)?;
            let notice = format!(
                "cannot reach Oryx ({e}): showing cached revision {}, which may be old",
                layout.revision
            );
            Ok(Loaded {
                layout,
                notice: Some(notice),
            })
        }
    }
}

/// Asks Oryx for one revision and returns the answer's text. No login: the layout must be public.
pub fn fetch(layout_id: &str, revision: &str) -> Result<String, String> {
    let query = format!(
        "query {{ layout(hashId: \"{layout_id}\", geometry: \"voyager\", revisionId: \"{revision}\") {{ \
         hashId title geometry revision {{ hashId qmkVersion title createdAt swatch \
         layers {{ title position color keys }} }} }} }}"
    );
    let body = serde_json::json!({ "query": query }).to_string();
    ureq::post("https://oryx.zsa.io/graphql")
        .config()
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .content_type("application/json")
        .send(&body)
        .and_then(|mut answer| answer.body_mut().read_to_string())
        .map_err(|e| e.to_string())
}

/// Turns Oryx's answer into the model.
pub fn parse(text: &str) -> Result<Layout, String> {
    let answer: Answer =
        serde_json::from_str(text).map_err(|e| format!("unexpected answer from Oryx: {e}"))?;
    let Some(raw) = answer.data.and_then(|data| data.layout) else {
        return Err("layout not found on Oryx, or it is private: make it public in Oryx".into());
    };
    let layers = raw.revision.layers.into_iter().map(|layer| {
        if layer.keys.len() != GEOMETRY.len() {
            return Err(format!(
                "layer {:?} has {} keys, the Voyager has {}",
                layer.title,
                layer.keys.len(),
                GEOMETRY.len()
            ));
        }
        let color = text_of(layer.color);
        let keys = layer.keys.into_iter().zip(GEOMETRY.iter());
        let keys = keys.map(|(key, at)| Key {
            label: label(&key),
            color: text_of(key.glow_color).or_else(|| color.clone()),
            column: at.column,
            row: at.row,
            x: at.x,
            y: at.y,
            w: at.w,
            h: at.h,
        });
        let keys = keys.collect();
        Ok(Layer {
            index: layer.position,
            title: layer.title,
            color,
            keys,
        })
    });
    Ok(Layout {
        title: raw.title,
        revision: raw.revision.hash_id,
        layers: layers.collect::<Result<_, _>>()?,
    })
}

/// The custom label, else a short name for the tap keycode, else the raw code.
fn label(key: &RawKey) -> String {
    if let Some(custom) = key.custom_label.as_deref().filter(|s| !s.is_empty()) {
        return custom.to_owned();
    }
    let Some(tap) = &key.tap else {
        return String::new();
    };
    let code = tap.code.as_deref().unwrap_or_default();
    if code == "MO" {
        return tap.layer.map_or_else(|| "MO".into(), |n| format!("MO {n}"));
    }
    let short = match code.strip_prefix("KC_").unwrap_or(code) {
        "TRANSPARENT" | "TRNS" | "NO" => "",
        "ENTER" | "ENT" => "Enter",
        "ESCAPE" | "ESC" => "Esc",
        "TAB" => "Tab",
        "SPACE" | "SPC" => "Space",
        "BSPC" | "BACKSPACE" => "Bksp",
        "DELETE" | "DEL" => "Del",
        "INSERT" | "INS" => "Ins",
        "CAPS_LOCK" | "CAPS" => "Caps",
        "PRINT_SCREEN" | "PSCR" => "PrtSc",
        "HOME" => "Home",
        "END" => "End",
        "PAGE_UP" | "PGUP" => "PgUp",
        "PAGE_DOWN" | "PGDN" => "PgDn",
        "LEFT" => "⬅",
        "RIGHT" => "➡",
        "UP" => "⬆",
        "DOWN" => "⬇",
        "LEFT_CTRL" | "LCTL" | "RIGHT_CTRL" | "RCTL" => "Ctrl",
        "LEFT_SHIFT" | "LSFT" | "RIGHT_SHIFT" | "RSFT" => "Shift",
        "LEFT_ALT" | "LALT" => "Alt",
        "RIGHT_ALT" | "RALT" => "AltGr",
        "LEFT_GUI" | "LGUI" | "RIGHT_GUI" | "RGUI" => "Super",
        "AUDIO_MUTE" => "Mute",
        "AUDIO_VOL_UP" => "Vol+",
        "AUDIO_VOL_DOWN" => "Vol-",
        "MEDIA_PLAY_PAUSE" => "Play",
        "MEDIA_STOP" => "Stop",
        "MEDIA_NEXT_TRACK" => "Next",
        "MEDIA_PREV_TRACK" => "Prev",
        "MINUS" | "MINS" => "-",
        "EQUAL" | "EQL" => "=",
        "PLUS" => "+",
        "GRAVE" | "GRV" => "`",
        "TILD" => "~",
        "QUOTE" | "QUOT" => "'",
        "DQUO" => "\"",
        "SCLN" | "SEMICOLON" => ";",
        "COLN" => ":",
        "COMMA" | "COMM" => ",",
        "DOT" => ".",
        "SLASH" | "SLSH" => "/",
        "BSLS" | "BACKSLASH" => "\\",
        "PIPE" => "|",
        "LBRC" | "LEFT_BRACKET" => "[",
        "RBRC" | "RIGHT_BRACKET" => "]",
        "LCBR" => "{",
        "RCBR" => "}",
        "LPRN" => "(",
        "RPRN" => ")",
        "LABK" => "<",
        "RABK" => ">",
        "EXLM" => "!",
        "AT" => "@",
        "HASH" => "#",
        "DLR" => "$",
        "PERC" => "%",
        "CIRC" => "^",
        "AMPR" => "&",
        "ASTR" => "*",
        "UNDS" => "_",
        "QUES" => "?",
        "QK_BOOT" => "Boot",
        "CW_TOGG" => "Caps Word",
        // Letters, digits and F-keys read fine without the prefix.
        rest if code.starts_with("KC_")
            && rest.len() <= 3
            && rest.bytes().all(|b| b.is_ascii_alphanumeric()) =>
        {
            rest
        }
        _ => code,
    };
    short.to_owned()
}

/// A color field whose format Oryx has not shown yet: kept when it is a string.
fn text_of(value: Option<Value>) -> Option<String> {
    value.and_then(|v| v.as_str().map(str::to_owned))
}

fn newest_json(dir: &Path) -> Option<PathBuf> {
    fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
        .filter_map(|entry| Some((entry.metadata().ok()?.modified().ok()?, entry.path())))
        .max()
        .map(|(_, path)| path)
}

/// Writes through a temporary file, so a crash never leaves half a cached answer.
fn write(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path)
}

#[derive(Deserialize)]
struct Geometry {
    keys: Vec<GeoKey>,
}

#[derive(Deserialize)]
struct GeoKey {
    row: u8,
    column: u8,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// Voyager key positions, `keys[n]` is Oryx key `n` (spike S3).
static GEOMETRY: LazyLock<Vec<GeoKey>> = LazyLock::new(|| {
    let text = include_str!("../tests/fixtures/voyager-geometry.json");
    serde_json::from_str::<Geometry>(text)
        .expect("compiled-in geometry parses")
        .keys
});

#[derive(Deserialize)]
struct Answer {
    data: Option<Data>,
}

#[derive(Deserialize)]
struct Data {
    layout: Option<RawLayout>,
}

#[derive(Deserialize)]
struct RawLayout {
    title: String,
    revision: RawRevision,
}

#[derive(Deserialize)]
struct RawRevision {
    #[serde(rename = "hashId")]
    hash_id: String,
    layers: Vec<RawLayer>,
}

#[derive(Deserialize)]
struct RawLayer {
    title: String,
    position: u8,
    color: Option<Value>,
    keys: Vec<RawKey>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawKey {
    tap: Option<Action>,
    glow_color: Option<Value>,
    custom_label: Option<String>,
}

#[derive(Deserialize)]
struct Action {
    code: Option<String>,
    layer: Option<u8>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::time::SystemTime;

    const FIXTURE: &str = include_str!("../tests/fixtures/oryx-layout.json");
    const NOT_FOUND: &str = r#"{"errors":[{"message":"NotFound","locations":[{"line":1,"column":9}],"path":["layout"]}],"data":{"layout":null}}"#;

    fn no_request(_: &str, _: &str) -> Result<String, String> {
        panic!("no request expected")
    }

    fn offline(_: &str, _: &str) -> Result<String, String> {
        Err("no network".into())
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("poorigator-layout-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn fixture_has_every_layer_with_52_keys_and_oryx_titles() {
        let layout = parse(FIXTURE).unwrap();
        assert_eq!(layout.title, "Voyager default layout");
        assert_eq!(layout.revision, "B495Jd");
        let layers: Vec<_> = layout
            .layers
            .iter()
            .map(|l| (l.index, l.title.as_str()))
            .collect();
        assert_eq!(layers, [(0, "Main"), (1, "Sym+Num"), (2, "Brd+Sys")]);
        assert!(layout.layers.iter().all(|l| l.keys.len() == 52));
    }

    #[test]
    fn keys_carry_matrix_column_and_row_from_the_geometry() {
        let keys = &parse(FIXTURE).unwrap().layers[0].keys;
        let at = |n: usize| (keys[n].column, keys[n].row);
        assert_eq!(
            [at(0), at(24), at(37), at(51)],
            [(1, 0), (0, 5), (5, 7), (6, 11)]
        );
    }

    #[test]
    fn labels_come_from_custom_label_or_the_keycode() {
        let layout = parse(FIXTURE).unwrap();
        let labels: Vec<_> = layout.layers[0]
            .keys
            .iter()
            .map(|k| k.label.as_str())
            .collect();
        assert_eq!(&labels[..3], ["=", "1", "2"]);
        let all: Vec<_> = layout
            .layers
            .iter()
            .flat_map(|l| &l.keys)
            .map(|k| &k.label)
            .collect();
        assert!(all.iter().any(|l| *l == "Prev Tab"));
        let key = |code: &str, layer| RawKey {
            tap: Some(Action {
                code: Some(code.into()),
                layer,
            }),
            glow_color: None,
            custom_label: None,
        };
        for (code, layer, want) in [
            ("KC_ENTER", None, "Enter"),
            ("KC_TRANSPARENT", None, ""),
            ("KC_F12", None, "F12"),
            ("KC_LEFT", None, "⬅"),
            ("MO", Some(2), "MO 2"),
            ("RGB_TOG", None, "RGB_TOG"),
            ("KC_MEDIA_EJECT", None, "KC_MEDIA_EJECT"),
        ] {
            assert_eq!(label(&key(code, layer)), want, "{code}");
        }
    }

    #[test]
    fn key_color_is_glow_color_else_the_layer_color() {
        let text = FIXTURE
            .replacen(r#""color":null,"keys""#, r##""color":"#112233","keys""##, 1)
            .replacen(r#""glowColor":null"#, r##""glowColor":"#abcdef""##, 1);
        let layout = parse(&text).unwrap();
        let colors: Vec<_> = layout.layers[0].keys[..2]
            .iter()
            .map(|k| k.color.as_deref())
            .collect();
        assert_eq!(colors, [Some("#abcdef"), Some("#112233")]);
        assert_eq!(layout.layers[1].keys[0].color, None);
    }

    #[test]
    fn a_cached_revision_is_used_without_a_request() {
        let cache = temp_dir("cached");
        let fetched = load(&cache, "E5AmY", "B495Jd", |_, _| Ok(FIXTURE.into())).unwrap();
        assert!(cache.join("E5AmY/B495Jd.json").is_file());
        let cached = load(&cache, "E5AmY", "B495Jd", no_request).unwrap();
        assert_eq!(cached, fetched);
        assert_eq!(cached.notice, None);
        fs::remove_dir_all(cache).unwrap();
    }

    #[test]
    fn without_network_the_newest_cached_revision_is_used_with_a_notice() {
        let cache = temp_dir("offline");
        fs::create_dir_all(cache.join("E5AmY")).unwrap();
        for (rev, age) in [("OldOne", 100), ("B495Jd", 10)] {
            let path = cache.join(format!("E5AmY/{rev}.json"));
            fs::write(&path, FIXTURE.replace("B495Jd", rev)).unwrap();
            let time = SystemTime::now() - Duration::from_secs(age);
            File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(time)
                .unwrap();
        }
        let loaded = load(&cache, "E5AmY", "NewRev", offline).unwrap();
        assert_eq!(loaded.layout.revision, "B495Jd");
        assert!(loaded.notice.unwrap().contains("may be old"));
        let nothing = load(&cache, "Other", "NewRev", offline).unwrap_err();
        assert!(nothing.contains("nothing is cached"), "{nothing}");
        fs::remove_dir_all(cache).unwrap();
    }

    #[test]
    fn not_found_says_missing_or_private_and_is_not_cached() {
        let cache = temp_dir("missing");
        let e = load(&cache, "Nope1", "Nope2", |_, _| Ok(NOT_FOUND.into())).unwrap_err();
        assert!(
            e.contains("not found") && e.contains("make it public"),
            "{e}"
        );
        assert!(!cache.join("Nope1").exists());
    }

    #[test]
    fn odd_ids_from_the_keyboard_are_refused_without_a_request() {
        for (id, rev) in [("../x", "B495Jd"), ("E5AmY", ""), ("E5AmY", "a\"b")] {
            assert!(load(Path::new("/nonexistent"), id, rev, no_request).is_err());
        }
    }
}
