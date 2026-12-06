use atomicwrites::{AllowOverwrite, AtomicFile, DisallowOverwrite};
use directories::ProjectDirs;
use global_hotkey::hotkey::{HotKey, Modifiers};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
};

const VERSION: u32 = 2;
const MAX_BYTES: u64 = 64 * 1024;
pub const SLOTS: usize = 9;
pub const DEFAULT_TITLE: &str = "World of Warcraft";
pub const MAX_LAYOUT_ENTRIES: usize = 64;
pub const THUMBNAIL_WIDTH: std::ops::RangeInclusive<u16> = 96..=960;
pub const THUMBNAIL_HEIGHT: std::ops::RangeInclusive<u16> = 54..=540;
/// Saved thumbnail positions must stay within a plausible virtual desktop.
pub const POSITION_LIMIT: i32 = 32_000;
pub const MAX_HIGHLIGHT_WIDTH: u8 = 10;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub version: u32,
    pub title_prefix: String,
    pub hotkeys: [String; SLOTS],
    /// Unused since the panel has a fixed size; kept so older settings files still load.
    pub panel_size: [f32; 2],
    pub always_on_top: bool,
    /// Minimizing the panel hides it in the system tray instead of the taskbar.
    pub minimize_to_tray: bool,
    /// Start with the panel hidden in the system tray.
    pub start_in_tray: bool,
    /// After switching to a client, minimize the other listed clients.
    pub minimize_inactive: bool,
    /// Do not show a thumbnail for the client that currently has focus.
    pub hide_active: bool,
    /// Hide all thumbnails while no candidate has focus.
    pub hide_when_inactive: bool,
    /// Turn all floating thumbnails off.
    pub pause_previews: bool,
    pub thumbnail_size: [u16; 2],
    pub thumbnail_opacity: u8,
    /// Upper bound for redraws where the OS does not compose thumbnails itself.
    pub preview_fps: u8,
    pub show_labels: bool,
    pub highlight_active: bool,
    /// Border colour of the active client's thumbnail (default: GreenYellow).
    pub highlight_color: [u8; 3],
    /// Border width in pixels; 0 disables the border.
    pub highlight_width: u8,
    pub lock_positions: bool,
    /// Screen positions of thumbnails, keyed by `app::layout_key`.
    pub layout: BTreeMap<String, [i32; 2]>,
    /// World of Warcraft folder used by Settings → Sync; empty until the user chooses one.
    pub wow_folder: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: VERSION,
            title_prefix: DEFAULT_TITLE.into(),
            hotkeys: Default::default(),
            panel_size: [460., 620.],
            always_on_top: false,
            minimize_to_tray: false,
            start_in_tray: false,
            minimize_inactive: false,
            hide_active: false,
            hide_when_inactive: false,
            pause_previews: false,
            thumbnail_size: [384, 216],
            thumbnail_opacity: 100,
            preview_fps: 30,
            show_labels: true,
            highlight_active: true,
            highlight_color: [173, 255, 47],
            highlight_width: 3,
            lock_positions: false,
            layout: BTreeMap::new(),
            wow_folder: String::new(),
        }
    }
}

/// The version 1 format, read only to migrate it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsV1 {
    #[allow(dead_code)]
    version: u32,
    title_prefix: String,
    hotkeys: [String; SLOTS],
    #[allow(dead_code)]
    preview_interval_ms: u64,
    thumbnail_width: u16,
    panel_size: [f32; 2],
    #[allow(dead_code)]
    compact: bool,
    always_on_top: bool,
    hide_active: bool,
    hide_panel_when_inactive: bool,
    pause_previews: bool,
}

impl From<SettingsV1> for Settings {
    fn from(old: SettingsV1) -> Self {
        let width = old
            .thumbnail_width
            .clamp(*THUMBNAIL_WIDTH.start(), *THUMBNAIL_WIDTH.end());
        Self {
            title_prefix: old.title_prefix,
            hotkeys: old.hotkeys,
            panel_size: old.panel_size,
            always_on_top: old.always_on_top,
            hide_active: old.hide_active,
            hide_when_inactive: old.hide_panel_when_inactive,
            pause_previews: old.pause_previews,
            thumbnail_size: [width, (width * 9 / 16).max(*THUMBNAIL_HEIGHT.start())],
            ..Self::default()
        }
    }
}

pub fn parse_binding(value: &str) -> Result<Option<HotKey>, String> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    let key = value
        .trim()
        .parse::<HotKey>()
        .map_err(|err| err.to_string())?;
    if !key
        .mods
        .intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::META)
    {
        return Err("Use Ctrl, Alt, or Super/Cmd in every binding.".into());
    }
    Ok(Some(HotKey::new_with_repeat(
        Some(key.mods),
        key.key,
        false,
    )))
}

impl Settings {
    pub fn validate(&self) -> Result<(), String> {
        if self.version != VERSION {
            return Err(format!("Unsupported settings version {}.", self.version));
        }
        let prefix = self.title_prefix.trim();
        if !(3..=128).contains(&prefix.chars().count()) || prefix.chars().any(char::is_control) {
            return Err("Window title prefix must be 3–128 printable characters.".into());
        }
        if !THUMBNAIL_WIDTH.contains(&self.thumbnail_size[0])
            || !THUMBNAIL_HEIGHT.contains(&self.thumbnail_size[1])
            || !(20..=100).contains(&self.thumbnail_opacity)
            || !(1..=60).contains(&self.preview_fps)
            || self.highlight_width > MAX_HIGHLIGHT_WIDTH
            || !(360.0..=3840.).contains(&self.panel_size[0])
            || !(240.0..=2160.).contains(&self.panel_size[1])
        {
            return Err(
                "Thumbnail size, opacity, frame rate, highlight width, or panel size is out of range.".into(),
            );
        }
        if self.layout.len() > MAX_LAYOUT_ENTRIES
            || self.layout.iter().any(|(key, pos)| {
                key.is_empty() || key.len() > 600 || pos.iter().any(|v| v.abs() > POSITION_LIMIT)
            })
        {
            return Err("Saved thumbnail layout is invalid.".into());
        }
        if self.wow_folder.chars().count() > 1024 || self.wow_folder.chars().any(char::is_control) {
            return Err("World of Warcraft folder is invalid.".into());
        }
        let mut keys = std::collections::HashSet::new();
        for (i, binding) in self.hotkeys.iter().enumerate() {
            if binding.len() > 80 {
                return Err(format!("Slot {} binding is too long.", i + 1));
            }
            if let Some(key) =
                parse_binding(binding).map_err(|err| format!("Slot {}: {err}", i + 1))?
                && !keys.insert(key.id())
            {
                return Err(format!("Slot {} duplicates another binding.", i + 1));
            }
        }
        Ok(())
    }
}

pub struct Store {
    path: Option<PathBuf>,
    writable: bool,
}

impl Store {
    pub fn open() -> (Self, Settings, Option<String>) {
        let path = ProjectDirs::from("", "", "wow-preview")
            .map(|dirs| dirs.config_dir().join("settings.json"));
        let Some(path) = path else {
            return (
                Self {
                    path,
                    writable: false,
                },
                Settings::default(),
                Some("No local configuration directory was found.".into()),
            );
        };
        Self::load(path)
    }

    fn load(path: PathBuf) -> (Self, Settings, Option<String>) {
        let result = read_settings(&path);
        let (settings, writable, notice) = match result {
            Ok(settings) => (settings, true, None),
            Err(error) => {
                let backup = path.with_file_name("settings.json.bak");
                let protected = AtomicFile::new(&backup, DisallowOverwrite)
                    .write(|file| std::io::copy(&mut File::open(&path)?, file).map(|_| ()))
                    .is_ok();
                let status = if protected {
                    "The original was preserved as settings.json.bak."
                } else {
                    "Could not back up the original. Saving is disabled; move the original aside and restart."
                };
                (
                    Settings::default(),
                    protected,
                    Some(format!("{error} {status}")),
                )
            }
        };
        (
            Self {
                path: Some(path),
                writable,
            },
            settings,
            notice,
        )
    }

    pub fn save(&self, settings: &Settings) -> Result<(), String> {
        if !self.writable {
            return Err("Saving is disabled for this session.".into());
        }
        settings.validate()?;
        let path = self.path.as_ref().ok_or("No settings path.")?;
        std::fs::create_dir_all(path.parent().ok_or("Invalid settings path.")?)
            .map_err(|err| err.to_string())?;
        let bytes = serde_json::to_vec_pretty(settings).map_err(|err| err.to_string())?;
        AtomicFile::new(path, AllowOverwrite)
            .write(|file| file.write_all(&bytes))
            .map_err(|err| err.to_string())
    }
}

fn read_settings(path: &Path) -> Result<Settings, String> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Settings::default()),
        Err(err) => return Err(format!("Settings could not be opened: {err}.")),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|err| err.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Settings file is larger than 64 KiB.".into());
    }
    let settings = decode(&bytes)?;
    settings.validate()?;
    Ok(settings)
}

fn decode(bytes: &[u8]) -> Result<Settings, String> {
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|err| format!("Invalid settings JSON: {err}."))?;
    let invalid = |err: serde_json::Error| format!("Invalid settings: {err}.");
    match value.get("version").and_then(serde_json::Value::as_u64) {
        Some(1) => serde_json::from_value::<SettingsV1>(value)
            .map(Settings::from)
            .map_err(invalid),
        Some(2) => serde_json::from_value(value).map_err(invalid),
        Some(version) => Err(format!("Unsupported settings version {version}.")),
        None => Err("Settings version is missing or invalid.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_format_round_trips() {
        let settings = Settings::default();
        let bytes = serde_json::to_vec(&settings).unwrap();
        let decoded = decode(&bytes).unwrap();
        assert!(decoded.validate().is_ok());
        assert_eq!(decoded.title_prefix, DEFAULT_TITLE);
        assert!(decode(br#"{"version":123}"#).is_err());
        assert!(decode(br#"{"version":1,"misspelled":true}"#).is_err());
        assert!(decode(b"{}").is_err());
    }

    #[test]
    fn validates_bindings_and_limits() {
        let mut settings = Settings::default();
        settings.hotkeys[0] = "Shift+1".into();
        assert!(settings.validate().is_err());
        settings.hotkeys[0] = "Ctrl+Alt+1".into();
        assert!(settings.validate().is_ok());
        settings.hotkeys[1] = "Alt+Control+1".into();
        assert!(settings.validate().is_err());
        settings.hotkeys[1].clear();
        settings.preview_fps = 0;
        assert!(settings.validate().is_err());
        settings.preview_fps = 30;
        settings.layout.insert("slot:1".into(), [40_000, 0]);
        assert!(settings.validate().is_err());
    }

    #[test]
    fn version_1_is_migrated() {
        let v1 = br#"{"version":1,"title_prefix":"World of Warcraft","hotkeys":["Ctrl+Alt+1","","","","","","","",""],
            "preview_interval_ms":750,"thumbnail_width":240,"panel_size":[550.0,440.0],"compact":true,
            "always_on_top":true,"hide_active":true,"hide_panel_when_inactive":true,"pause_previews":false}"#;
        let settings = decode(v1).unwrap();
        assert!(settings.validate().is_ok());
        assert_eq!(settings.version, 2);
        assert_eq!(settings.hotkeys[0], "Ctrl+Alt+1");
        assert_eq!(settings.thumbnail_size, [240, 135]);
        assert!(settings.always_on_top && settings.hide_active && settings.hide_when_inactive);
    }

    #[test]
    fn future_format_is_backed_up_before_replacement() {
        let dir =
            std::env::temp_dir().join(format!("wow-preview-config-test-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("settings.json");
        let original = br#"{"version":99,"future":true}"#;
        std::fs::write(&path, original).unwrap();
        let (store, settings, notice) = Store::load(path.clone());
        assert!(notice.unwrap().contains("preserved"));
        store.save(&settings).unwrap();
        assert_eq!(
            std::fs::read(dir.join("settings.json.bak")).unwrap(),
            original
        );
        std::fs::write(&path, original).unwrap();
        let (store, settings, _) = Store::load(path.clone());
        assert!(store.save(&settings).is_err());
        assert_eq!(std::fs::read(path).unwrap(), original);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
