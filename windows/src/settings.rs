//! Persistent Windows launcher settings, folder aliases, Quick Switch pins, and Phase 3 config.

use crate::hotkey::HotKeyConfig;
use crate::protocol::{DefaultFileAction, QuickSwitchFolder};
use crate::security::write_private_atomic;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const MIN_CLIPBOARD_LIMIT: usize = 20;
pub const MAX_CLIPBOARD_LIMIT: usize = 1000;
pub const DEFAULT_CLIPBOARD_LIMIT: usize = 200;

/// Release channel used when checking for Windows updates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    #[default]
    Stable,
    Prerelease,
}

/// Configured OpenAI-compatible AI/translation provider metadata (API key lives in `SecretStore`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiProviderConfig {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub model: String,
}

fn default_true() -> bool {
    true
}

fn default_theme_mode() -> String {
    "system".to_string()
}

fn default_clipboard_limit() -> usize {
    DEFAULT_CLIPBOARD_LIMIT
}

fn default_translation_target_lang() -> String {
    "zh-CN".to_string()
}

fn default_embedding_backend() -> String {
    "gemma".to_string()
}

fn default_local_openai_url() -> String {
    "http://127.0.0.1:11434/v1".to_string()
}

fn default_gemma_mirror() -> String {
    "auto".to_string()
}

/// Normalizes an embedding backend identifier (`"local_openai"` or `"gemma"`).
pub fn normalize_embedding_backend(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "local_openai" => "local_openai",
        _ => "gemma",
    }
}

/// Pure helper deciding whether a Windows GeoID (`45` = China mainland) or BCP-47 locale
/// should default to the China HF-Mirror (`"hf_mirror"`).
pub fn is_china_mirror_region(geo_id: i32, locale_name: &str) -> bool {
    const GEOID_CHINA: i32 = 45;
    if geo_id == GEOID_CHINA {
        return true;
    }
    let lower = locale_name.trim().to_ascii_lowercase();
    lower == "zh-cn" || lower.ends_with("-cn")
}

/// Detects whether the current host region is mainland China for automatic mirror selection.
pub fn detect_china_region() -> bool {
    #[cfg(windows)]
    {
        const GEOCLASS_NATION: u32 = 16;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetUserGeoID(geo_class: u32) -> i32;
            fn GetUserDefaultLocaleName(lp_locale_name: *mut u16, cch_locale_name: i32) -> i32;
        }
        let geo_id = unsafe { GetUserGeoID(GEOCLASS_NATION) };
        let mut buf = [0u16; 85];
        let len = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
        let locale = if len > 1 {
            String::from_utf16_lossy(&buf[..(len as usize - 1)])
        } else {
            String::new()
        };
        is_china_mirror_region(geo_id, &locale)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Normalizes a Gemma download mirror identifier (`"auto"`, `"hf_mirror"`, or `"huggingface"`).
pub fn normalize_gemma_mirror(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "hf_mirror" => "hf_mirror",
        "huggingface" => "huggingface",
        _ => "auto",
    }
}

/// Resolves `"auto"` into `"hf_mirror"` (China) or `"huggingface"` (elsewhere).
pub fn resolve_effective_gemma_mirror(raw: &str) -> &'static str {
    match normalize_gemma_mirror(raw) {
        "hf_mirror" => "hf_mirror",
        "huggingface" => "huggingface",
        _ => {
            if detect_china_region() {
                "hf_mirror"
            } else {
                "huggingface"
            }
        }
    }
}

/// Persisted user configuration for `lumen-win`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WinSettings {
    pub default_file_action: DefaultFileAction,
    pub folder_aliases: BTreeMap<String, PathBuf>,
    pub quick_switch_folders: Vec<QuickSwitchFolder>,
    pub hotkey: HotKeyConfig,
    pub locale: Option<String>,
    #[serde(default = "default_theme_mode")]
    pub theme_mode: String,
    #[serde(default = "default_true")]
    pub clipboard_enabled: bool,
    #[serde(default = "default_clipboard_limit")]
    pub clipboard_limit: usize,
    #[serde(default = "default_true")]
    pub selection_enabled: bool,
    #[serde(default = "default_true")]
    pub bookmarks_enabled: bool,
    #[serde(default = "default_true")]
    pub currency_auto_refresh: bool,
    #[serde(default = "default_true")]
    pub scripts_enabled: bool,
    #[serde(default)]
    pub scripts_folder: Option<PathBuf>,
    #[serde(default)]
    pub ai_providers: Vec<AiProviderConfig>,
    #[serde(default)]
    pub active_ai_provider_id: Option<String>,
    #[serde(default = "default_translation_target_lang")]
    pub translation_target_lang: String,
    #[serde(default = "default_true")]
    pub mft_acceleration_enabled: bool,
    #[serde(default)]
    pub gemma_semantic_enabled: bool,
    #[serde(default = "default_embedding_backend")]
    pub embedding_backend: String,
    #[serde(default = "default_local_openai_url")]
    pub local_openai_url: String,
    #[serde(default)]
    pub local_openai_model: String,
    #[serde(default = "default_gemma_mirror")]
    pub gemma_mirror: String,
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub update_channel: UpdateChannel,
    #[serde(default = "default_true")]
    pub explorer_quicklook_enabled: bool,
    #[serde(default)]
    pub show_recent_files: bool,
}

impl Default for WinSettings {
    fn default() -> Self {
        Self {
            default_file_action: DefaultFileAction::default(),
            folder_aliases: BTreeMap::new(),
            quick_switch_folders: Vec::new(),
            hotkey: HotKeyConfig::default(),
            locale: None,
            theme_mode: default_theme_mode(),
            clipboard_enabled: true,
            clipboard_limit: DEFAULT_CLIPBOARD_LIMIT,
            selection_enabled: true,
            bookmarks_enabled: true,
            currency_auto_refresh: true,
            scripts_enabled: true,
            scripts_folder: None,
            ai_providers: Vec::new(),
            active_ai_provider_id: None,
            translation_target_lang: default_translation_target_lang(),
            mft_acceleration_enabled: true,
            gemma_semantic_enabled: false,
            embedding_backend: default_embedding_backend(),
            local_openai_url: default_local_openai_url(),
            local_openai_model: String::new(),
            gemma_mirror: default_gemma_mirror(),
            auto_check_updates: true,
            update_channel: UpdateChannel::Stable,
            explorer_quicklook_enabled: true,
            show_recent_files: false,
        }
    }
}

impl WinSettings {
    /// Returns the default JSON configuration path (portable or per-user).
    pub fn default_path() -> PathBuf {
        crate::paths::lumen_data_dir().join("windows-settings.json")
    }

    /// Returns the active Lumen data directory (parent of `default_path()`).
    pub fn data_dir() -> PathBuf {
        crate::paths::lumen_data_dir()
    }

    /// Loads settings from `path`, returning defaults if the file does not exist yet.
    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read settings at {}", path.display()))?;
        let mut loaded: Self = serde_json::from_str(&raw)
            .with_context(|| format!("failed to parse settings at {}", path.display()))?;
        loaded.normalize();
        Ok(loaded)
    }

    /// Persists settings atomically as formatted JSON with current-user-only private permissions.
    pub fn save(&self, path: &Path) -> Result<()> {
        let mut normalized = self.clone();
        normalized.normalize();
        let mut payload = serde_json::to_vec_pretty(&normalized)?;
        payload.push(b'\n');
        write_private_atomic(path, &payload)
    }

    /// Clamps and normalizes bounded configuration fields in place.
    pub fn normalize(&mut self) {
        self.clipboard_limit = clamp_clipboard_limit(self.clipboard_limit);
        self.theme_mode = normalize_theme_mode(&self.theme_mode).to_string();
        let trimmed_lang = self.translation_target_lang.trim();
        if trimmed_lang.is_empty() {
            self.translation_target_lang = default_translation_target_lang();
        } else {
            self.translation_target_lang = trimmed_lang.to_string();
        }
        if let Some(active) = &self.active_ai_provider_id
            && !self.ai_providers.iter().any(|p| p.id == *active)
        {
            self.active_ai_provider_id = self.ai_providers.first().map(|p| p.id.clone());
        }
        self.embedding_backend = normalize_embedding_backend(&self.embedding_backend).to_string();
        let trimmed_url = self.local_openai_url.trim().trim_end_matches('/');
        self.local_openai_url = if trimmed_url.is_empty() {
            default_local_openai_url()
        } else {
            trimmed_url.to_string()
        };
        self.local_openai_model = self.local_openai_model.trim().to_string();
        self.gemma_mirror = normalize_gemma_mirror(&self.gemma_mirror).to_string();
    }

    /// Normalizes an embedding backend identifier (`"local_openai"` or `"gemma"`).
    pub fn normalize_embedding_backend(raw: &str) -> &'static str {
        normalize_embedding_backend(raw)
    }

    /// Normalizes a Gemma download mirror identifier (`"auto"`, `"hf_mirror"`, or `"huggingface"`).
    pub fn normalize_gemma_mirror(raw: &str) -> &'static str {
        normalize_gemma_mirror(raw)
    }

    /// Resolves the active download mirror (`"hf_mirror"` or `"huggingface"`), applying
    /// automatic region detection when `gemma_mirror` is `"auto"`.
    pub fn effective_gemma_mirror(&self) -> &'static str {
        resolve_effective_gemma_mirror(&self.gemma_mirror)
    }

    /// Updates semantic embedding backend, loopback Local OpenAI endpoint/model, and Gemma mirror.
    pub fn set_embedding_config(&mut self, backend: &str, url: &str, model: &str, mirror: &str) {
        self.embedding_backend = normalize_embedding_backend(backend).to_string();
        let trimmed_url = url.trim().trim_end_matches('/');
        self.local_openai_url = if trimmed_url.is_empty() {
            default_local_openai_url()
        } else {
            trimmed_url.to_string()
        };
        self.local_openai_model = model.trim().to_string();
        self.gemma_mirror = normalize_gemma_mirror(mirror).to_string();
    }

    /// Updates theme mode (`"system"`, `"light"`, or `"dark"`).
    pub fn set_theme_mode(&mut self, mode: &str) {
        self.theme_mode = normalize_theme_mode(mode).to_string();
    }

    /// Updates clipboard history enablement and clamped retention limit (`20..=1000`).
    pub fn set_clipboard_config(&mut self, enabled: bool, limit: usize) {
        self.clipboard_enabled = enabled;
        self.clipboard_limit = clamp_clipboard_limit(limit);
    }

    /// Updates the default translation target language code when non-empty.
    pub fn set_translation_target_lang(&mut self, lang: &str) {
        let trimmed = lang.trim();
        if !trimmed.is_empty() {
            self.translation_target_lang = trimmed.to_string();
        }
    }

    /// Inserts or updates an OpenAI-compatible AI provider profile and optionally sets it active.
    pub fn upsert_ai_provider(
        &mut self,
        id: Option<&str>,
        name: &str,
        base_url: &str,
        model: &str,
        set_active: bool,
    ) -> AiProviderConfig {
        let trimmed_id = id.map(str::trim).filter(|s| !s.is_empty());
        let resolved_id = match trimmed_id {
            Some(existing) => existing.to_string(),
            None => self.next_provider_id(name),
        };
        let entry = AiProviderConfig {
            id: resolved_id.clone(),
            name: name.trim().to_string(),
            base_url: base_url.trim().trim_end_matches('/').to_string(),
            model: model.trim().to_string(),
        };

        if let Some(slot) = self.ai_providers.iter_mut().find(|p| p.id == resolved_id) {
            *slot = entry.clone();
        } else {
            self.ai_providers.push(entry.clone());
        }

        if set_active || self.active_ai_provider_id.is_none() {
            self.active_ai_provider_id = Some(resolved_id);
        }
        entry
    }

    /// Removes an AI provider by `id` and reassigns `active_ai_provider_id` if needed.
    pub fn delete_ai_provider(&mut self, id: &str) -> bool {
        let before = self.ai_providers.len();
        self.ai_providers.retain(|p| p.id != id);
        let removed = self.ai_providers.len() < before;
        if removed && self.active_ai_provider_id.as_deref() == Some(id) {
            self.active_ai_provider_id = self.ai_providers.first().map(|p| p.id.clone());
        }
        removed
    }

    /// Returns the currently active AI provider, or the first configured provider if unset.
    pub fn active_ai_provider(&self) -> Option<&AiProviderConfig> {
        if let Some(active_id) = self.active_ai_provider_id.as_deref()
            && let Some(found) = self.ai_providers.iter().find(|p| p.id == active_id)
        {
            return Some(found);
        }
        self.ai_providers.first()
    }

    fn next_provider_id(&self, name: &str) -> String {
        let slug: String = name
            .trim()
            .chars()
            .filter_map(|c| {
                if c.is_ascii_alphanumeric() {
                    Some(c.to_ascii_lowercase())
                } else if c == ' ' || c == '-' || c == '_' {
                    Some('-')
                } else {
                    None
                }
            })
            .collect();
        let base = slug.trim_matches('-');
        let prefix = if base.is_empty() { "provider" } else { base };
        if !self.ai_providers.iter().any(|p| p.id == prefix) {
            return prefix.to_string();
        }
        let mut idx = 2usize;
        loop {
            let candidate = format!("{prefix}-{idx}");
            if !self.ai_providers.iter().any(|p| p.id == candidate) {
                return candidate;
            }
            idx += 1;
        }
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

/// Returns whether Lumen is configured to launch at Windows sign-in (`HKCU\...\Run\Lumen`).
pub fn get_launch_at_login() -> bool {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::ERROR_SUCCESS;
        use windows::Win32::System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, REG_SZ, REG_VALUE_TYPE, RegCloseKey,
            RegOpenKeyExW, RegQueryValueExW,
        };
        use windows::core::w;

        struct RegKeyGuard(HKEY);
        impl Drop for RegKeyGuard {
            fn drop(&mut self) {
                if !self.0.is_invalid() {
                    unsafe {
                        let _ = RegCloseKey(self.0);
                    }
                }
            }
        }

        let mut hkey = HKEY::default();
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
                None,
                KEY_QUERY_VALUE,
                &mut hkey,
            )
        };
        if status != ERROR_SUCCESS || hkey.is_invalid() {
            return false;
        }
        let _guard = RegKeyGuard(hkey);

        let mut val_type = REG_VALUE_TYPE::default();
        let mut size: u32 = 0;
        let query_status = unsafe {
            RegQueryValueExW(
                hkey,
                w!("Lumen"),
                None,
                Some(&mut val_type),
                None,
                Some(&mut size),
            )
        };
        if query_status != ERROR_SUCCESS || val_type != REG_SZ || size <= 2 {
            return false;
        }

        let mut buf = vec![0u8; size as usize];
        let mut read_size = size;
        let read_status = unsafe {
            RegQueryValueExW(
                hkey,
                w!("Lumen"),
                None,
                Some(&mut val_type),
                Some(buf.as_mut_ptr()),
                Some(&mut read_size),
            )
        };
        if read_status != ERROR_SUCCESS || val_type != REG_SZ || read_size < 2 {
            return false;
        }
        let units: Vec<u16> = buf[..(read_size as usize)]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .take_while(|&ch| ch != 0)
            .collect();
        !String::from_utf16_lossy(&units).trim().is_empty()
    }

    #[cfg(not(windows))]
    {
        false
    }
}

/// Enables or disables launching Lumen at Windows sign-in (`HKCU\...\Run\Lumen`).
pub fn set_launch_at_login(enabled: bool) -> Result<()> {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
        use windows::Win32::System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
            RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW,
        };
        use windows::core::{HRESULT, PCWSTR, w};

        struct RegKeyGuard(HKEY);
        impl Drop for RegKeyGuard {
            fn drop(&mut self) {
                if !self.0.is_invalid() {
                    unsafe {
                        let _ = RegCloseKey(self.0);
                    }
                }
            }
        }

        const RUN_SUBKEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

        if enabled {
            let exe = std::env::current_exe().context("failed to resolve current executable")?;
            let command = format!("\"{}\"", exe.display());
            let bytes: Vec<u8> = command
                .encode_utf16()
                .chain(std::iter::once(0))
                .flat_map(u16::to_le_bytes)
                .collect();

            let mut hkey = HKEY::default();
            let status = unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    RUN_SUBKEY,
                    None,
                    PCWSTR::null(),
                    REG_OPTION_NON_VOLATILE,
                    KEY_SET_VALUE,
                    None,
                    &mut hkey,
                    None,
                )
            };
            if status != ERROR_SUCCESS {
                return Err(windows::core::Error::from_hresult(HRESULT::from_win32(
                    status.0,
                )))
                .context("RegCreateKeyExW failed for HKCU Run key");
            }
            let _guard = RegKeyGuard(hkey);

            let set_status =
                unsafe { RegSetValueExW(hkey, w!("Lumen"), None, REG_SZ, Some(&bytes)) };
            if set_status != ERROR_SUCCESS {
                return Err(windows::core::Error::from_hresult(HRESULT::from_win32(
                    set_status.0,
                )))
                .context("RegSetValueExW failed for Lumen launch-at-login value");
            }
        } else {
            let mut hkey = HKEY::default();
            let status = unsafe {
                RegOpenKeyExW(
                    HKEY_CURRENT_USER,
                    RUN_SUBKEY,
                    None,
                    KEY_SET_VALUE,
                    &mut hkey,
                )
            };
            if status == ERROR_FILE_NOT_FOUND {
                return Ok(());
            }
            if status != ERROR_SUCCESS {
                return Err(windows::core::Error::from_hresult(HRESULT::from_win32(
                    status.0,
                )))
                .context("RegOpenKeyExW failed for HKCU Run key");
            }
            let _guard = RegKeyGuard(hkey);

            let del_status = unsafe { RegDeleteValueW(hkey, w!("Lumen")) };
            if del_status != ERROR_SUCCESS && del_status != ERROR_FILE_NOT_FOUND {
                return Err(windows::core::Error::from_hresult(HRESULT::from_win32(
                    del_status.0,
                )))
                .context("RegDeleteValueW failed for Lumen launch-at-login value");
            }
        }
        Ok(())
    }

    #[cfg(not(windows))]
    {
        let _ = enabled;
        Ok(())
    }
}

fn clamp_clipboard_limit(limit: usize) -> usize {
    limit.clamp(MIN_CLIPBOARD_LIMIT, MAX_CLIPBOARD_LIMIT)
}

fn normalize_theme_mode(mode: &str) -> &'static str {
    match mode.trim().to_ascii_lowercase().as_str() {
        "light" => "light",
        "dark" => "dark",
        _ => "system",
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
        format!("{trimmed}\\").to_ascii_lowercase()
    } else if trimmed.is_empty() && !normalized.is_empty() {
        "\\".to_string()
    } else {
        trimmed.to_ascii_lowercase()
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
        assert_eq!(loaded.theme_mode, "system");
        assert!(loaded.clipboard_enabled);
        assert_eq!(loaded.clipboard_limit, 200);
        assert!(loaded.selection_enabled);
        assert!(loaded.bookmarks_enabled);
        assert!(loaded.currency_auto_refresh);
        assert!(loaded.scripts_enabled);
        assert_eq!(loaded.translation_target_lang, "zh-CN");
        assert!(loaded.mft_acceleration_enabled);
        assert!(!loaded.gemma_semantic_enabled);
        assert!(loaded.auto_check_updates);
        assert!(!WinSettings::default_path().as_os_str().is_empty());
        assert_eq!(
            Some(WinSettings::data_dir().as_path()),
            WinSettings::default_path().parent()
        );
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
        settings.set_theme_mode("dark");
        settings.set_clipboard_config(false, 5000);
        settings.scripts_folder = Some(PathBuf::from(r"C:\Users\alice\Scripts"));
        settings.save(&path).expect("initial save");

        let first = WinSettings::load(&path).expect("reload first");
        assert_eq!(first.clipboard_limit, MAX_CLIPBOARD_LIMIT);
        assert_eq!(first.theme_mode, "dark");
        assert!(!first.clipboard_enabled);
        assert_eq!(
            first.scripts_folder,
            Some(PathBuf::from(r"C:\Users\alice\Scripts"))
        );

        // Overwrite existing file cleanly without leaving temp files behind.
        assert!(settings.set_folder_alias("work", PathBuf::from(r"D:\Work")));
        assert!(settings.remove_folder_alias("DOCS"));
        settings.set_default_file_action(DefaultFileAction::Open);
        settings.save(&path).expect("overwrite save");

        let second = WinSettings::load(&path).expect("reload second");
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
    fn backwards_compatible_phase2_json_and_provider_helpers_work() {
        let dir = unique_temp_dir("phase2-compat");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("legacy.json");
        let legacy_json = r#"{
            "default_file_action": "reveal",
            "folder_aliases": { "docs": "C:\\Docs" },
            "quick_switch_folders": [],
            "hotkey": { "modifiers": 1, "vk": 32 },
            "locale": "en-US"
        }"#;
        fs::write(&path, legacy_json).unwrap();

        let loaded = WinSettings::load(&path).expect("load Phase 2 JSON");
        assert_eq!(loaded.default_file_action, DefaultFileAction::Reveal);
        assert_eq!(loaded.locale.as_deref(), Some("en-US"));
        assert_eq!(loaded.theme_mode, "system");
        assert!(loaded.clipboard_enabled);
        assert_eq!(loaded.clipboard_limit, 200);
        assert!(loaded.selection_enabled);
        assert!(loaded.bookmarks_enabled);
        assert!(loaded.currency_auto_refresh);
        assert!(loaded.scripts_enabled);
        assert_eq!(loaded.translation_target_lang, "zh-CN");
        assert!(loaded.mft_acceleration_enabled);
        assert!(!loaded.gemma_semantic_enabled);
        assert!(loaded.auto_check_updates);

        // Phase 4 fields roundtrip cleanly when explicitly set.
        let mut p4 = loaded.clone();
        p4.mft_acceleration_enabled = true;
        p4.gemma_semantic_enabled = true;
        p4.auto_check_updates = false;
        let p4_path = dir.join("phase4.json");
        p4.save(&p4_path).expect("save phase4 settings");
        let p4_loaded = WinSettings::load(&p4_path).expect("load phase4 settings");
        assert!(p4_loaded.mft_acceleration_enabled);
        assert!(p4_loaded.gemma_semantic_enabled);
        assert!(!p4_loaded.auto_check_updates);

        // Clamping lower and upper bounds on load + setter.
        let low_limit_json = r#"{ "clipboard_limit": 3, "theme_mode": "INVALID" }"#;
        fs::write(&path, low_limit_json).unwrap();
        let mut clamped = WinSettings::load(&path).expect("load clamped JSON");
        assert_eq!(clamped.clipboard_limit, 20);
        assert_eq!(clamped.theme_mode, "system");
        clamped.set_clipboard_config(true, 9999);
        assert_eq!(clamped.clipboard_limit, 1000);
        clamped.set_clipboard_config(true, 1);
        assert_eq!(clamped.clipboard_limit, 20);

        // Provider CRUD & active selection helpers.
        let p1 = clamped.upsert_ai_provider(
            None,
            "OpenAI",
            "https://api.openai.com/v1/",
            "gpt-4o-mini",
            true,
        );
        assert_eq!(p1.id, "openai");
        assert_eq!(p1.base_url, "https://api.openai.com/v1");
        assert_eq!(
            clamped.active_ai_provider().map(|p| p.id.as_str()),
            Some("openai")
        );

        let p2 = clamped.upsert_ai_provider(
            None,
            "OpenAI",
            "http://127.0.0.1:11434/v1",
            "qwen2.5",
            false,
        );
        assert_eq!(p2.id, "openai-2");
        assert_eq!(
            clamped.active_ai_provider().map(|p| p.id.as_str()),
            Some("openai")
        );

        assert!(clamped.delete_ai_provider("openai"));
        assert_eq!(
            clamped.active_ai_provider().map(|p| p.id.as_str()),
            Some("openai-2")
        );
        assert!(!clamped.delete_ai_provider("nonexistent"));

        clamped.set_translation_target_lang("ja");
        assert_eq!(clamped.translation_target_lang, "ja");
        clamped.set_translation_target_lang("   ");
        assert_eq!(clamped.translation_target_lang, "ja");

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

    #[test]
    fn embedding_config_defaults_normalization_and_roundtrip() {
        let dir = unique_temp_dir("embedding-config");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");

        // Legacy JSON missing all new embedding fields loads cleanly with defaults.
        fs::write(&path, r#"{"theme_mode":"dark"}"#).unwrap();
        let loaded = WinSettings::load(&path).expect("load legacy settings");
        assert_eq!(loaded.embedding_backend, "gemma");
        assert_eq!(loaded.local_openai_url, "http://127.0.0.1:11434/v1");
        assert_eq!(loaded.local_openai_model, "");
        assert_eq!(loaded.gemma_mirror, "auto");

        assert_eq!(normalize_embedding_backend("local_openai"), "local_openai");
        assert_eq!(
            WinSettings::normalize_embedding_backend(" LOCAL_OPENAI "),
            "local_openai"
        );
        assert_eq!(normalize_embedding_backend("unknown"), "gemma");
        assert_eq!(normalize_gemma_mirror("hf_mirror"), "hf_mirror");
        assert_eq!(
            WinSettings::normalize_gemma_mirror(" HF_MIRROR "),
            "hf_mirror"
        );
        assert_eq!(normalize_gemma_mirror("huggingface"), "huggingface");
        assert_eq!(normalize_gemma_mirror("other"), "auto");
        assert!(is_china_mirror_region(45, "en-US"));
        assert!(is_china_mirror_region(0, "zh-CN"));
        assert!(is_china_mirror_region(0, "zh-Hans-CN"));
        assert!(!is_china_mirror_region(244, "en-US"));
        assert!(!is_china_mirror_region(237, "zh-TW"));

        let mut updated = loaded;
        updated.set_embedding_config(
            "LOCAL_OPENAI",
            " http://127.0.0.1:11434/v1/ ",
            " nomic-embed-text ",
            "hf_mirror",
        );
        updated.save(&path).expect("save updated embedding config");

        let reloaded = WinSettings::load(&path).expect("reload embedding config");
        assert_eq!(reloaded.embedding_backend, "local_openai");
        assert_eq!(reloaded.local_openai_url, "http://127.0.0.1:11434/v1");
        assert_eq!(reloaded.local_openai_model, "nomic-embed-text");
        assert_eq!(reloaded.gemma_mirror, "hf_mirror");

        // Invalid persisted values normalize safely on load.
        fs::write(
            &path,
            r#"{"embedding_backend":"bogus","local_openai_url":"  ","local_openai_model":" bge-m3 ","gemma_mirror":"bogus"}"#,
        )
        .unwrap();
        let normalized = WinSettings::load(&path).expect("load normalized embedding config");
        assert_eq!(normalized.embedding_backend, "gemma");
        assert_eq!(normalized.local_openai_url, "http://127.0.0.1:11434/v1");
        assert_eq!(normalized.local_openai_model, "bge-m3");
        assert_eq!(normalized.gemma_mirror, "auto");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_channel_defaults_roundtrip_and_legacy_compat() {
        assert_eq!(UpdateChannel::default(), UpdateChannel::Stable);
        assert_eq!(
            serde_json::to_string(&UpdateChannel::Stable).unwrap(),
            "\"stable\""
        );
        assert_eq!(
            serde_json::to_string(&UpdateChannel::Prerelease).unwrap(),
            "\"prerelease\""
        );
        assert_eq!(
            serde_json::from_str::<UpdateChannel>("\"stable\"").unwrap(),
            UpdateChannel::Stable
        );
        assert_eq!(
            serde_json::from_str::<UpdateChannel>("\"prerelease\"").unwrap(),
            UpdateChannel::Prerelease
        );

        let dir = unique_temp_dir("update-channel");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");

        // Legacy JSON missing `update_channel` defaults to `Stable`.
        fs::write(&path, r#"{"auto_check_updates":true}"#).unwrap();
        let legacy = WinSettings::load(&path).expect("load legacy settings");
        assert_eq!(legacy.update_channel, UpdateChannel::Stable);

        // Roundtrip `"prerelease"` and `"stable"` through WinSettings::save/load.
        let mut settings = legacy;
        settings.update_channel = UpdateChannel::Prerelease;
        settings.save(&path).expect("save prerelease channel");
        let raw = fs::read_to_string(&path).unwrap();
        assert!(raw.contains("\"update_channel\": \"prerelease\""));
        let reloaded = WinSettings::load(&path).expect("reload prerelease channel");
        assert_eq!(reloaded.update_channel, UpdateChannel::Prerelease);

        settings.update_channel = UpdateChannel::Stable;
        settings.save(&path).expect("save stable channel");
        let reloaded_stable = WinSettings::load(&path).expect("reload stable channel");
        assert_eq!(reloaded_stable.update_channel, UpdateChannel::Stable);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn explorer_quicklook_enabled_defaults_true_and_roundtrips() {
        assert!(WinSettings::default().explorer_quicklook_enabled);

        let dir = unique_temp_dir("explorer-quicklook");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");

        // Legacy JSON missing `explorer_quicklook_enabled` defaults to `true`.
        fs::write(&path, r#"{"clipboard_enabled":true}"#).unwrap();
        let legacy = WinSettings::load(&path).expect("load legacy settings");
        assert!(legacy.explorer_quicklook_enabled);

        let mut updated = legacy;
        updated.explorer_quicklook_enabled = false;
        updated.save(&path).expect("save false");
        let reloaded = WinSettings::load(&path).expect("reload false");
        assert!(!reloaded.explorer_quicklook_enabled);

        let _ = fs::remove_dir_all(&dir);
    }
}
