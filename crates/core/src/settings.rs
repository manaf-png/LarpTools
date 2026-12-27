//! Settings as JSON in %LOCALAPPDATA%\<app>.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::APP_NAME;
use crate::output::OutputDir;
use crate::tool::Options;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

/// Colour of the surfaces, in light and dark.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tint {
    #[default]
    Grey,
    Midnight,
    Forest,
    Rose,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Window {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: Theme,
    pub tint: Tint,
    pub see_through: bool,
    pub snow: bool,
    pub sidebar_folded: bool,
    pub output: OutputDir,
    pub open_folder_when_done: bool,
    pub notifications: bool,
    pub jobs: usize,
    pub window: Option<Window>,
    /// Last-used options by tool id. Never passwords.
    pub options: BTreeMap<String, Options>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            tint: Tint::Grey,
            see_through: true,
            snow: false,
            sidebar_folded: false,
            output: OutputDir::Dated,
            open_folder_when_done: false,
            notifications: true,
            jobs: 2,
            window: None,
            options: BTreeMap::new(),
        }
    }
}

/// %LOCALAPPDATA%\<app>
pub fn data_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from).join(APP_NAME)
}

impl Settings {
    /// A missing or damaged file gives the defaults.
    pub fn load(path: &Path) -> Self {
        let mut s: Self = match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                tracing::warn!(%e, "settings file is damaged, using defaults");
                Self::default()
            }),
            Err(_) => Self::default(),
        };
        s.jobs = s.jobs.clamp(1, 4);
        s
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        // Write next to it, then swap, so a crash cannot leave half a file.
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        fs::rename(tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_damage() {
        let dir = std::env::temp_dir().join(format!("wb-set-{}", uuid::Uuid::new_v4()));
        let path = dir.join("settings.json");
        assert_eq!(Settings::load(&path), Settings::default());
        let defs = [crate::tool::OptionDef::number("n", "N", (0.0, 9.0, 0.5), 2.5, "")];
        let mut s = Settings {
            jobs: 3,
            sidebar_folded: true,
            output: OutputDir::Fixed("C:/x".into()),
            ..Settings::default()
        };
        s.options.insert("t".into(), Options::load(&defs, None));
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path), s);
        fs::write(&path, "{\"jobs\": 2, \"theme\"").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        fs::write(&path, "{\"jobs\": 99}").unwrap();
        assert_eq!(Settings::load(&path).jobs, 4);
        assert!(!Settings::load(&path).sidebar_folded, "a file from before the setting existed");
        fs::remove_dir_all(dir).unwrap();
    }
}
