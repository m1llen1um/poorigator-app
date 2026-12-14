//! The settings file, `$XDG_CONFIG_HOME/poorigator/config.toml`. The active profile is not in it:
//! every start is "regular", then in Automatic the Voyager picks it (F2).

use std::path::{Path, PathBuf};
use std::{env, fs, io};

use serde::{Deserialize, Serialize};

use crate::ipc::Profile;

/// Written on first start. `Config::default()` must match it (tested).
pub const DEFAULT_TOML: &str = r#"[m575]
hyprland_device = "ergo-m575-mouse"
usb_id = "046d:b027"

[profiles]
regular = 0           # whole degrees, clockwise
voyager_mount = 0
mode = "manual"       # or "automatic": the Voyager plugged in picks "voyager_mount"
return_delay_ms = 5000 # automatic: the Voyager gone this long picks "regular"

[mouse_layer]
delay_ms = 650        # the Navigator's default
threshold = 10        # ball counts in 100 ms, per axis (QMK's auto mouse default)
# layer = 3           # unset until picked (card 11 or 14)
# key = { column = 0, row = 0 }

[scroll]
speed = 1.0
# key = { column = 0, row = 0 }

[appearance]
theme = "dark"        # or "light": every open window follows
"#;

/// The allowed `scroll.speed`.
pub const SPEED: std::ops::RangeInclusive<f64> = 0.01..=100.0;

/// The allowed `profiles.return_delay_ms`.
pub const RETURN_DELAY_MS: std::ops::RangeInclusive<u64> = 0..=600_000;

// `serde(default)` everywhere: a file from an older version, missing a newer field, still loads.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub m575: M575,
    pub profiles: Profiles,
    pub mouse_layer: MouseLayer,
    pub scroll: Scroll,
    pub appearance: Appearance,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct M575 {
    pub hyprland_device: String,
    pub usb_id: String,
}

/// The angles are whole degrees, clockwise.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profiles {
    pub regular: i32,
    pub voyager_mount: i32,
    pub mode: ProfileMode,
    /// Automatic: how long the Voyager is gone before "regular".
    pub return_delay_ms: u64,
}

/// Who picks the active profile (F2).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileMode {
    /// By hand only.
    #[default]
    Manual,
    /// The Voyager plugged in means "Voyager mount", gone for `return_delay_ms` means "regular".
    Automatic,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MouseLayer {
    pub delay_ms: u64,
    pub threshold: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<Key>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Scroll {
    pub speed: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<Key>,
}

/// The window's look.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub theme: Theme,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    Light,
    #[default]
    Dark,
}

/// A Voyager key by position, as `zapp-core` reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Key {
    pub column: u8,
    pub row: u8,
}

/// One whole section, as `set_config` carries it: `{"mouse_layer": {...}}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Section {
    M575(M575),
    Profiles(Profiles),
    MouseLayer(MouseLayer),
    Scroll(Scroll),
    Appearance(Appearance),
}

impl Default for M575 {
    fn default() -> Self {
        M575 {
            hyprland_device: "ergo-m575-mouse".into(),
            usb_id: "046d:b027".into(),
        }
    }
}

impl Default for Profiles {
    fn default() -> Self {
        Profiles {
            regular: 0,
            voyager_mount: 0,
            mode: ProfileMode::Manual,
            return_delay_ms: 5000,
        }
    }
}

impl Default for MouseLayer {
    fn default() -> Self {
        MouseLayer {
            delay_ms: 650,
            threshold: 10,
            layer: None,
            key: None,
        }
    }
}

impl Default for Scroll {
    fn default() -> Self {
        Scroll {
            speed: 1.0,
            key: None,
        }
    }
}

impl Config {
    pub fn set(&mut self, section: Section) {
        match section {
            Section::M575(s) => self.m575 = s,
            Section::Profiles(s) => self.profiles = s,
            Section::MouseLayer(s) => self.mouse_layer = s,
            Section::Scroll(s) => self.scroll = s,
            Section::Appearance(s) => self.appearance = s,
        }
    }

    /// What the types cannot say. Checked on load and before every save.
    pub fn check(&self) -> Result<(), String> {
        // The name goes into a Lua string in the Hyprland command.
        let device = &self.m575.hyprland_device;
        if device.contains(['"', '\\', '\n', '\r']) {
            return Err(format!(
                "m575.hyprland_device must not contain a quote, a backslash or a newline: {device:?}"
            ));
        }
        // It scales whole wheel units: NaN or a huge value would break them.
        let speed = self.scroll.speed;
        if !SPEED.contains(&speed) {
            return Err(format!(
                "scroll.speed must be between 0.01 and 100: {speed}"
            ));
        }
        let delay = self.profiles.return_delay_ms;
        if !RETURN_DELAY_MS.contains(&delay) {
            return Err(format!(
                "profiles.return_delay_ms must be between 0 and 600000: {delay}"
            ));
        }
        Ok(())
    }
}

impl Profiles {
    pub fn get(&self, name: Profile) -> i32 {
        match name {
            Profile::Regular => self.regular,
            Profile::VoyagerMount => self.voyager_mount,
        }
    }

    pub fn set(&mut self, name: Profile, degrees: i32) {
        match name {
            Profile::Regular => self.regular = degrees,
            Profile::VoyagerMount => self.voyager_mount = degrees,
        }
    }
}

/// `$XDG_CONFIG_HOME/poorigator/config.toml`, or `~/.config/poorigator/config.toml`.
pub fn path() -> Result<PathBuf, String> {
    let base = match env::var_os("XDG_CONFIG_HOME").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => {
            PathBuf::from(env::var_os("HOME").ok_or("neither XDG_CONFIG_HOME nor HOME is set")?)
                .join(".config")
        }
    };
    Ok(base.join("poorigator").join("config.toml"))
}

/// Reads the settings. A missing file is created with the defaults. A broken file is left alone:
/// the defaults are used and the problem is returned for the status.
pub fn load_or_create(path: &Path) -> (Config, Option<String>) {
    let problem = match fs::read_to_string(path) {
        Ok(text) => match toml::from_str::<Config>(&text)
            .map_err(|e| e.to_string())
            .and_then(|config| config.check().map(|()| config))
        {
            Ok(config) => return (config, None),
            Err(e) => format!("{} is broken, running with defaults: {e}", path.display()),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => match write(path, DEFAULT_TOML) {
            Ok(()) => return (Config::default(), None),
            Err(e) => format!("cannot create {}: {e}", path.display()),
        },
        Err(e) => format!("cannot read {}: {e}", path.display()),
    };
    (Config::default(), Some(problem))
}

/// Saves the settings. The default file's comments are not kept.
pub fn save(path: &Path, config: &Config) -> Result<(), String> {
    let text = toml::to_string(config).map_err(|e| format!("cannot encode the settings: {e}"))?;
    write(path, &text).map_err(|e| format!("cannot save {}: {e}", path.display()))
}

/// Writes through a temporary file, so a crash never leaves half a settings file.
fn write(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("toml.tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_file_matches_default_settings() {
        assert_eq!(
            toml::from_str::<Config>(DEFAULT_TOML).unwrap(),
            Config::default()
        );
    }

    #[test]
    fn saved_settings_load_back_the_same() {
        let mut config = Config::default();
        config.mouse_layer.layer = Some(3);
        config.profiles.mode = ProfileMode::Automatic;
        config.scroll.key = Some(Key { column: 5, row: 2 });
        let text = toml::to_string(&config).unwrap();
        assert_eq!(toml::from_str::<Config>(&text).unwrap(), config);
    }

    #[test]
    fn missing_fields_take_defaults() {
        let config: Config = toml::from_str("[profiles]\nregular = 35\n").unwrap();
        assert_eq!(config.profiles.regular, 35);
        assert_eq!(config.mouse_layer.delay_ms, 650);
        assert_eq!(config.appearance.theme, Theme::Dark);
    }

    #[test]
    fn a_file_without_the_profile_mode_loads_as_manual_with_a_5000_ms_delay() {
        let config: Config = toml::from_str("[profiles]\nregular = 35\n").unwrap();
        assert_eq!(config.profiles.mode, ProfileMode::Manual);
        assert_eq!(config.profiles.return_delay_ms, 5000);
    }

    #[test]
    fn return_delay_over_ten_minutes_is_refused() {
        let mut config = Config::default();
        config.profiles.return_delay_ms = 600_000;
        assert_eq!(config.check(), Ok(()));
        config.profiles.return_delay_ms = 600_001;
        assert!(config.check().is_err());
    }

    #[test]
    fn the_user_guide_names_every_setting() {
        let guide = include_str!("../docs/usage.md");
        let mut config = Config::default();
        // Unset fields are left out of the file: set them, so they are checked too.
        config.mouse_layer.layer = Some(0);
        config.mouse_layer.key = Some(Key { column: 0, row: 0 });
        config.scroll.key = config.mouse_layer.key;
        let sections = toml::Table::try_from(&config).unwrap();
        for (section, fields) in &sections {
            for field in fields.as_table().unwrap().keys() {
                let name = format!("{section}.{field}");
                assert!(guide.contains(&name), "docs/usage.md does not name {name}");
            }
        }
    }

    #[test]
    fn scroll_speed_out_of_range_is_refused() {
        for speed in [0.0, -1.0, 101.0, f64::NAN] {
            let mut config = Config::default();
            config.scroll.speed = speed;
            assert!(config.check().is_err(), "{speed}");
        }
    }

    #[test]
    fn device_name_that_breaks_the_lua_string_is_a_problem() {
        let path = env::temp_dir().join(format!("poorigator-cfg-{}.toml", std::process::id()));
        for name in [r#"a"b"#, r"a\b", "a\nb"] {
            let mut config = Config::default();
            config.m575.hyprland_device = name.into();
            fs::write(&path, toml::to_string(&config).unwrap()).unwrap();
            let (loaded, problem) = load_or_create(&path);
            assert_eq!(loaded, Config::default());
            assert!(problem.unwrap().contains("hyprland_device"), "{name:?}");
        }
        fs::remove_file(path).unwrap();
    }
}
