//! Persistent Windows launcher settings, folder aliases, and Quick Switch pins.

use crate::hotkey::HotKeyConfig;
use crate::protocol::{DefaultFileAction, QuickSwitchFolder};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static SAVE_COUNTER: AtomicU64 = AtomicU64::new(0);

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
            if let Some(profile) = std::env::var_os("USERPROFILE")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
            {
                return profile
                    .join("AppData")
                    .join("Local")
                    .join("Lumen")
                    .join("windows-settings.json");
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
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read settings at {}", path.display()))?;
        serde_json::from_str(&raw)
            .with_context(|| format!("failed to parse settings at {}", path.display()))
    }

    /// Persists settings atomically as formatted JSON using a same-directory temp file.
    pub fn save(&self, path: &Path) -> Result<()> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create settings dir {}", parent.display()))?;

        let mut payload = serde_json::to_vec_pretty(self)?;
        payload.push(b'\n');

        let stem = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("windows-settings.json");
        let pid = std::process::id();

        let (tmp_path, mut tmp_file) = loop {
            let seq = SAVE_COUNTER.fetch_add(1, Ordering::Relaxed);
            let candidate = parent.join(format!(".{stem}.{pid}.{seq}.tmp"));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(file) => break (candidate, file),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(err).with_context(|| {
                        format!(
                            "failed to create temp settings file {}",
                            candidate.display()
                        )
                    });
                }
            }
        };

        let mut cleanup = TempFileGuard::new(tmp_path.clone());
        tmp_file.write_all(&payload)?;
        tmp_file.sync_all()?;
        drop(tmp_file);

        atomic_replace(&tmp_path, path)?;
        cleanup.disarm();
        Ok(())
    }

    /// Adds or updates a folder alias (`@alias` prefix stripped, lowercased).
    pub fn set_folder_alias(&mut self, alias: &str, path: PathBuf) -> bool {
        let Some(key) = normalize_alias_key(alias) else {
            return false;
        };
        let path_str = path.to_string_lossy();
        let trimmed_path = path_str.trim();
        if trimmed_path.is_empty() {
            return false;
        }
        // Remove any legacy mixed-case entry before inserting the normalized key.
        self.folder_aliases
            .retain(|existing, _| !existing.eq_ignore_ascii_case(&key));
        self.folder_aliases.insert(key, PathBuf::from(trimmed_path));
        true
    }

    /// Removes a folder alias matching `alias` (case-insensitive, optional leading `@`).
    pub fn remove_folder_alias(&mut self, alias: &str) -> bool {
        let Some(key) = normalize_alias_key(alias) else {
            return false;
        };
        let before = self.folder_aliases.len();
        self.folder_aliases
            .retain(|existing, _| !existing.eq_ignore_ascii_case(&key));
        self.folder_aliases.len() < before
    }

    /// Resolves a folder alias token (with or without leading `@`).
    pub fn resolve_folder_alias(&self, alias: &str) -> Option<&PathBuf> {
        let key = normalize_alias_key(alias)?;
        self.folder_aliases.get(&key).or_else(|| {
            self.folder_aliases
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(&key))
                .map(|(_, v)| v)
        })
    }

    /// Adds or promotes a pinned Quick Switch folder, deduplicating paths case-insensitively.
    pub fn add_quick_switch_pin(&mut self, path: PathBuf, name: Option<String>) -> bool {
        let raw = path.to_string_lossy().trim().to_string();
        if raw.is_empty() {
            return false;
        }
        let normalized_new = normalize_path_key(&raw);
        let display_name = name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| {
                raw.trim_end_matches(['\\', '/'])
                    .rsplit(['\\', '/'])
                    .next()
                    .filter(|n| !n.is_empty())
                    .unwrap_or(&raw)
                    .to_string()
            });

        if let Some(existing) = self
            .quick_switch_folders
            .iter_mut()
            .find(|item| normalize_path_key(&item.path) == normalized_new)
        {
            existing.path = raw;
            existing.name = display_name;
            existing.pinned = true;
            return true;
        }

        self.quick_switch_folders.push(QuickSwitchFolder {
            path: raw,
            name: display_name,
            pinned: true,
        });
        true
    }

    /// Updates the default Enter action (`Open` vs `Reveal`) for file search results.
    pub fn set_default_file_action(&mut self, action: DefaultFileAction) {
        self.default_file_action = action;
    }
}

fn normalize_alias_key(alias: &str) -> Option<String> {
    let key = alias.trim().trim_start_matches('@').trim().to_lowercase();
    if key.is_empty()
        || key
            .chars()
            .any(|c| c.is_whitespace() || c == '/' || c == '\\')
    {
        return None;
    }
    Some(key)
}

fn normalize_path_key(path: &str) -> String {
    let normalized = path.trim().replace('/', "\\");
    let trimmed = normalized.trim_end_matches('\\');
    if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
        format!("{}\\ ", trimmed).trim().to_ascii_lowercase()
    } else if trimmed.is_empty() && !normalized.is_empty() {
        "\\".to_string()
    } else {
        trimmed.to_ascii_lowercase()
    }
}

struct TempFileGuard {
    path: Option<PathBuf>,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    fn disarm(&mut self) {
        self.path = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = fs::remove_file(path);
        }
    }
}

fn atomic_replace(tmp_path: &Path, dest_path: &Path) -> Result<()> {
    #[cfg(not(windows))]
    {
        fs::rename(tmp_path, dest_path).with_context(|| {
            format!(
                "failed to replace {} with {}",
                dest_path.display(),
                tmp_path.display()
            )
        })
    }

    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Storage::FileSystem::{
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
            REPLACEFILE_WRITE_THROUGH, ReplaceFileW,
        };
        use windows_core::PCWSTR;

        fn to_wide(p: &Path) -> Vec<u16> {
            p.as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect()
        }

        let src_w = to_wide(tmp_path);
        let dst_w = to_wide(dest_path);

        if dest_path.exists()
            && unsafe {
                ReplaceFileW(
                    PCWSTR::from_raw(dst_w.as_ptr()),
                    PCWSTR::from_raw(src_w.as_ptr()),
                    PCWSTR::null(),
                    REPLACEFILE_WRITE_THROUGH,
                    None,
                    None,
                )
            }
            .is_ok()
        {
            return Ok(());
        }

        unsafe {
            MoveFileExW(
                PCWSTR::from_raw(src_w.as_ptr()),
                PCWSTR::from_raw(dst_w.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        }
        .with_context(|| {
            format!(
                "failed to atomically replace {} with {}",
                dest_path.display(),
                tmp_path.display()
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "lumen-win-settings-{name}-{}-{nanos}",
            std::process::id()
        ))
    }

    #[test]
    fn defaults_and_missing_file_load_cleanly() {
        let dir = unique_temp_dir("missing");
        let path = dir.join("settings.json");
        let loaded = WinSettings::load(&path).expect("missing file returns defaults");
        assert_eq!(loaded, WinSettings::default());
        assert_eq!(loaded.default_file_action, DefaultFileAction::Open);
        assert!(loaded.folder_aliases.is_empty());
        assert!(loaded.quick_switch_folders.is_empty());
        assert_eq!(loaded.hotkey, HotKeyConfig::default());
        assert!(!WinSettings::default_path().as_os_str().is_empty());
    }

    #[test]
    fn save_and_load_roundtrip_replaces_existing_atomically() {
        let dir = unique_temp_dir("roundtrip");
        let path = dir.join("nested").join("windows-settings.json");

        let mut settings = WinSettings::default();
        settings.set_default_file_action(DefaultFileAction::Reveal);
        assert!(settings.set_folder_alias("@Docs", PathBuf::from(r"C:\Users\alice\Documents")));
        assert!(settings.add_quick_switch_pin(
            PathBuf::from(r"C:\Users\alice\Downloads"),
            Some("Downloads".to_string())
        ));
        settings.locale = Some("zh-CN".to_string());
        settings.save(&path).expect("initial save");

        let first = WinSettings::load(&path).expect("reload first");
        assert_eq!(first, settings);

        // Overwrite existing file cleanly without leaving temp files behind.
        assert!(settings.set_folder_alias("work", PathBuf::from(r"D:\Work")));
        assert!(settings.remove_folder_alias("DOCS"));
        settings.set_default_file_action(DefaultFileAction::Open);
        settings.save(&path).expect("overwrite save");

        let second = WinSettings::load(&path).expect("reload second");
        assert_eq!(second, settings);
        assert_eq!(
            second.folder_aliases.get("work"),
            Some(&PathBuf::from(r"D:\Work"))
        );
        assert!(second.resolve_folder_alias("@docs").is_none());

        let leftover_tmps: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(
            leftover_tmps.is_empty(),
            "leftover temp files: {leftover_tmps:?}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn alias_pin_and_default_action_helpers_validate_and_deduplicate() {
        let mut settings = WinSettings::default();

        assert!(!settings.set_folder_alias("", PathBuf::from(r"C:\Docs")));
        assert!(!settings.set_folder_alias("bad alias", PathBuf::from(r"C:\Docs")));
        assert!(!settings.set_folder_alias("a/b", PathBuf::from(r"C:\Docs")));
        assert!(!settings.set_folder_alias("docs", PathBuf::new()));

        assert!(settings.set_folder_alias("@Proj", PathBuf::from(r"D:\Projects")));
        assert_eq!(
            settings.resolve_folder_alias("proj"),
            Some(&PathBuf::from(r"D:\Projects"))
        );
        assert!(settings.remove_folder_alias("@PROJ"));
        assert!(settings.folder_aliases.is_empty());

        assert!(!settings.add_quick_switch_pin(PathBuf::new(), None));
        assert!(settings.add_quick_switch_pin(PathBuf::from(r"C:\Users\alice\Desktop\"), None));
        assert_eq!(settings.quick_switch_folders.len(), 1);
        assert_eq!(settings.quick_switch_folders[0].name, "Desktop");
        assert!(settings.quick_switch_folders[0].pinned);

        // Case-insensitive + slash-normalized deduplication updates existing item.
        assert!(settings.add_quick_switch_pin(
            PathBuf::from("c:/users/alice/desktop"),
            Some("My Desktop".to_string())
        ));
        assert_eq!(settings.quick_switch_folders.len(), 1);
        assert_eq!(settings.quick_switch_folders[0].name, "My Desktop");
    }
}
