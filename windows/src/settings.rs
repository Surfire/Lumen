//! Persistent Windows launcher settings, folder aliases, and Quick Switch pins.

use crate::hotkey::HotKeyConfig;
use crate::protocol::{DefaultFileAction, QuickSwitchFolder};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Persisted user configuration for `lumen-win`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WinSettings {
    pub default_file_action: DefaultFileAction,
    pub folder_aliases: BTreeMap<String, PathBuf>,
    pub quick_switch_folders: Vec<QuickSwitchFolder>,
    pub hotkey: HotKeyConfig,
    pub locale: Option<String>,
}

impl WinSettings {
    /// Returns the default per-user JSON configuration path.
    pub fn default_path() -> PathBuf {
        #[cfg(windows)]
        {
            if let Some(dir) = std::env::var_os("LOCALAPPDATA")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
            {
                return dir.join("Lumen").join("windows-settings.json");
            }
        }
        let base = std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        base.join(".lumen").join("windows-settings.json")
    }

    /// Loads settings from `path`, returning defaults if the file does not exist yet.
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)?;
        Ok(serde_json::from_str(&raw)?)
    }

    /// Persists settings cleanly as formatted JSON.
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let raw = serde_json::to_string_pretty(self)?;
        fs::write(path, raw)?;
        Ok(())
    }
}
