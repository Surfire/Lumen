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

/// Persisted launcher position for a single monitor key.
/// Backward-compatible with legacy `{ x, y }` entries while storing work-area-relative
/// logical DIP anchors and stable display identifiers for mixed-DPI multi-monitor setups.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedPanelPosition {
    pub x: i32,
    pub y: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_x_dip: Option<i32>,
    /// Horizontal center as a fraction of the work area, independent of panel width.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center_x_ppm: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_y_dip: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_dpi: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_id: Option<String>,
}

impl SavedPanelPosition {
    /// Creates a legacy physical-only position entry (retained for compatibility tests/helpers).
    pub fn legacy(x: i32, y: i32) -> Self {
        Self {
            x,
            y,
            anchor_x_dip: None,
            center_x_ppm: None,
            anchor_y_dip: None,
            anchor_dpi: None,
            display_id: None,
        }
    }

    /// Captures a work-area-relative logical DIP anchor supporting negative monitor coordinates
    /// and mixed-DPI scaling changes.
    pub fn from_work_area(
        phys_x: i32,
        phys_y: i32,
        work_area: (i32, i32, i32, i32),
        dpi: u32,
        display_id: Option<String>,
    ) -> Self {
        let effective_dpi = dpi.max(96) as i64;
        let dx_phys = (phys_x as i64) - (work_area.0 as i64);
        let dy_phys = (phys_y as i64) - (work_area.1 as i64);
        let round_dip = |delta: i64| -> i32 {
            if delta >= 0 {
                ((delta * 96 + effective_dpi / 2) / effective_dpi) as i32
            } else {
                ((delta * 96 - effective_dpi / 2) / effective_dpi) as i32
            }
        };
        Self {
            x: phys_x,
            y: phys_y,
            anchor_x_dip: Some(round_dip(dx_phys)),
            center_x_ppm: None,
            anchor_y_dip: Some(round_dip(dy_phys)),
            anchor_dpi: Some(dpi.max(96)),
            display_id: display_id.filter(|s| !s.trim().is_empty()),
        }
    }

    pub(crate) fn from_panel(
        (x, y, width): (i32, i32, i32),
        work: (i32, i32, i32, i32),
        dpi: u32,
        display_id: &str,
    ) -> Self {
        let mut position = Self::from_work_area(x, y, work, dpi, Some(display_id.to_owned()));
        let span = i64::from((work.2 - work.0).max(1));
        // Use the same integer midpoint in both directions, including odd widths.
        let center = i64::from(x) - i64::from(work.0) + i64::from(width / 2);
        let ppm = (center * 1_000_000 + span / 2) / span;
        position.center_x_ppm = Some(ppm.clamp(0, 1_000_000) as u32);
        position
    }

    pub(crate) fn panel_origin(
        &self,
        work: (i32, i32, i32, i32),
        dpi: u32,
        width: i32,
    ) -> (i32, i32) {
        let (x, y) = self.resolve_phys_origin(work, dpi);
        let Some(ppm) = self.center_x_ppm else {
            return (x, y);
        };
        let offset =
            (i64::from(work.2 - work.0) * i64::from(ppm.min(1_000_000)) + 500_000) / 1_000_000;
        (work.0 + offset as i32 - width / 2, y)
    }

    /// Resolves this saved position into physical screen coordinates inside `work_area` at `dpi`.
    /// Prefers relative logical DIP anchors when present, falling back to legacy `{ x, y }`.
    pub fn resolve_phys_origin(&self, work_area: (i32, i32, i32, i32), dpi: u32) -> (i32, i32) {
        if let (Some(ax), Some(ay)) = (self.anchor_x_dip, self.anchor_y_dip) {
            let eff = dpi.max(96) as i64;
            let scale = |dip: i32| -> i32 {
                let v = dip as i64 * eff;
                if v >= 0 {
                    ((v + 48) / 96) as i32
                } else {
                    ((v - 48) / 96) as i32
                }
            };
            (
                work_area.0.saturating_add(scale(ax)),
                work_area.1.saturating_add(scale(ay)),
            )
        } else {
            (self.x, self.y)
        }
    }
}

/// User-defined custom web quicklink (`keyword <query>` or `keyword`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomQuicklink {
    pub id: String,
    pub name: String,
    pub keyword: String,
    pub url_template: String,
    #[serde(default)]
    pub pinned: bool,
}

/// User-pinned application surfaced in the empty-panel home list.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PinnedApp {
    pub name: String,
    pub path: PathBuf,
}

/// Release channel used when checking for Windows updates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    #[default]
    Stable,
    Prerelease,
}

fn default_agent_thinking_level() -> String {
    "auto".to_string()
}

/// Normalizes the persisted Agent thinking level (`"auto"`, `"off"`, `"low"`, `"medium"`, `"high"`).
pub fn normalize_agent_thinking_level(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "off" => "off",
        "low" => "low",
        "medium" => "medium",
        "high" => "high",
        _ => "auto",
    }
}

/// Maps a persisted thinking level string to the shared Rust agent enum.
pub fn parse_agent_thinking_level(raw: &str) -> lumen::agent::types::ThinkingLevel {
    match normalize_agent_thinking_level(raw) {
        "off" => lumen::agent::types::ThinkingLevel::Off,
        "low" => lumen::agent::types::ThinkingLevel::Low,
        "medium" => lumen::agent::types::ThinkingLevel::Medium,
        "high" => lumen::agent::types::ThinkingLevel::High,
        _ => lumen::agent::types::ThinkingLevel::Auto,
    }
}

fn default_agent_approval_policy() -> String {
    "auto_safe".to_string()
}

/// Normalizes the persisted Agent approval policy (`"ask"`, `"auto_safe"`, or `"auto_all"`).
pub fn normalize_agent_approval_policy(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "ask" => "ask",
        "auto_all" => "auto_all",
        _ => "auto_safe",
    }
}

/// Maps a persisted approval policy string to the shared Rust agent enum.
pub fn parse_agent_approval_policy(raw: &str) -> lumen::agent::types::ApprovalPolicy {
    match normalize_agent_approval_policy(raw) {
        "ask" => lumen::agent::types::ApprovalPolicy::Ask,
        "auto_all" => lumen::agent::types::ApprovalPolicy::AutoAll,
        _ => lumen::agent::types::ApprovalPolicy::AutoSafe,
    }
}

fn default_ai_api_format() -> String {
    "openai_chat".to_string()
}

/// Normalizes an AI provider wire protocol (`"openai_chat"` or `"anthropic_messages"`).
pub fn normalize_ai_api_format(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "anthropic_messages" | "anthropic" => "anthropic_messages",
        _ => "openai_chat",
    }
}

/// Maps a persisted API format string to the shared Rust agent enum.
pub fn parse_provider_api_format(raw: &str) -> lumen::agent::types::ProviderApiFormat {
    match normalize_ai_api_format(raw) {
        "anthropic_messages" => lumen::agent::types::ProviderApiFormat::AnthropicMessages,
        _ => lumen::agent::types::ProviderApiFormat::OpenAiChat,
    }
}

/// SecretStore entry key for the Agent Web Search API key (encrypted via Windows DPAPI).
pub const WEB_SEARCH_SECRET_KEY: &str = "agent-web-search";

/// Normalizes an Agent web search provider identifier (`"deepseek"`, `"tavily"`, `"exa"`, `"searxng"`, or `""`).
pub fn normalize_web_search_provider(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "deepseek" => "deepseek",
        "tavily" => "tavily",
        "exa" => "exa",
        "searxng" => "searxng",
        _ => "",
    }
}

/// Resolved Agent Web Search & Fetch configuration ready to pass into `RunRequest.web_search`.
///
/// The API key is hydrated from DPAPI-backed [`crate::security::SecretStore`] at runtime,
/// omitted from JSON serialization, and redacted in `Debug` output.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WinWebSearchSettings {
    pub enabled: bool,
    pub provider: String,
    #[serde(skip_serializing)]
    pub api_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    pub allow_lan_http: bool,
    pub allow_web_fetch: bool,
}

impl WinWebSearchSettings {
    /// Converts resolved Windows web search settings into the shared Rust agent config
    /// (returning `None` when disabled to keep `RunRequest` compact).
    pub fn into_agent_config(self) -> Option<lumen::agent::types::WebSearchConfig> {
        if !self.enabled && !self.allow_web_fetch {
            return None;
        }
        Some(lumen::agent::types::WebSearchConfig {
            enabled: self.enabled,
            provider: self.provider,
            api_key: self.api_key,
            base_url: self.base_url,
            allow_lan_http: self.allow_lan_http,
            allow_web_fetch: self.allow_web_fetch,
        })
    }
}

impl std::fmt::Debug for WinWebSearchSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let redacted_key = self.api_key.as_ref().map(|_| "<redacted>");
        f.debug_struct("WinWebSearchSettings")
            .field("enabled", &self.enabled)
            .field("provider", &self.provider)
            .field("api_key", &redacted_key)
            .field("base_url", &self.base_url)
            .field("allow_lan_http", &self.allow_lan_http)
            .field("allow_web_fetch", &self.allow_web_fetch)
            .finish()
    }
}

/// Configured AI/translation provider metadata (API key lives in `SecretStore`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiProviderConfig {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub model: String,
    #[serde(default = "default_ai_api_format")]
    pub api_format: String,
}

impl AiProviderConfig {
    pub fn resolved_api_format(&self) -> &'static str {
        normalize_ai_api_format(&self.api_format)
    }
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

/// Optional user-configurable global window tiling shortcuts (`#166`).
///
/// All 6 actions default to `None` (OFF by default) so system shortcuts are never hijacked
/// and legacy `windows-settings.json` files deserialize seamlessly.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TilingHotkeysConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_half: Option<HotKeyConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_half: Option<HotKeyConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maximize: Option<HotKeyConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub center: Option<HotKeyConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swap: Option<HotKeyConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotate: Option<HotKeyConfig>,
}

impl TilingHotkeysConfig {
    pub const fn is_empty(&self) -> bool {
        self.left_half.is_none()
            && self.right_half.is_none()
            && self.maximize.is_none()
            && self.center.is_none()
            && self.swap.is_none()
            && self.rotate.is_none()
    }

    pub const fn get(
        &self,
        action: lumen_domain::window_layout::TilingHotkeyAction,
    ) -> Option<HotKeyConfig> {
        use lumen_domain::window_layout::TilingHotkeyAction as A;
        match action {
            A::LeftHalf => self.left_half,
            A::RightHalf => self.right_half,
            A::Maximize => self.maximize,
            A::Center => self.center,
            A::Swap => self.swap,
            A::Rotate => self.rotate,
        }
    }

    pub fn set(
        &mut self,
        action: lumen_domain::window_layout::TilingHotkeyAction,
        config: Option<HotKeyConfig>,
    ) {
        use lumen_domain::window_layout::TilingHotkeyAction as A;
        match action {
            A::LeftHalf => self.left_half = config,
            A::RightHalf => self.right_half = config,
            A::Maximize => self.maximize = config,
            A::Center => self.center = config,
            A::Swap => self.swap = config,
            A::Rotate => self.rotate = config,
        }
    }

    pub fn configured_entries(
        &self,
    ) -> Vec<(
        lumen_domain::window_layout::TilingHotkeyAction,
        HotKeyConfig,
    )> {
        lumen_domain::window_layout::TilingHotkeyAction::ALL
            .into_iter()
            .filter_map(|action| self.get(action).map(|cfg| (action, cfg)))
            .collect()
    }

    pub fn find_action_for(
        &self,
        candidate: HotKeyConfig,
    ) -> Option<lumen_domain::window_layout::TilingHotkeyAction> {
        lumen_domain::window_layout::TilingHotkeyAction::ALL
            .into_iter()
            .find(|&action| self.get(action) == Some(candidate))
    }
}

fn default_clipboard_sensitive_ttl() -> u64 {
    lumen_domain::clipboard_policy::DEFAULT_SENSITIVE_TTL_SECS
}

/// Persisted user configuration for `lumen-win`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WinSettings {
    pub default_file_action: DefaultFileAction,
    pub folder_aliases: BTreeMap<String, PathBuf>,
    pub quick_switch_folders: Vec<QuickSwitchFolder>,
    pub hotkey: HotKeyConfig,
    #[serde(default)]
    pub clipboard_hotkey: Option<HotKeyConfig>,
    #[serde(default, skip_serializing_if = "TilingHotkeysConfig::is_empty")]
    pub tiling_hotkeys: TilingHotkeysConfig,
    pub locale: Option<String>,
    #[serde(default = "default_theme_mode")]
    pub theme_mode: String,
    #[serde(default)]
    pub clipboard_enabled: bool,
    #[serde(default)]
    pub clipboard_default_migrated: bool,
    #[serde(default)]
    pub clipboard_migration_pending: bool,
    #[serde(default)]
    pub skip_clip_delete_confirmation: bool,
    #[serde(default)]
    pub clipboard_feedback_sound: bool,
    #[serde(default)]
    pub clipboard_feedback_hud: bool,
    #[serde(default)]
    pub clipboard_hud_default_v17_migrated: bool,
    #[serde(default = "default_clipboard_limit")]
    pub clipboard_limit: usize,
    #[serde(default = "default_clipboard_sensitive_ttl")]
    pub clipboard_sensitive_ttl_secs: u64,
    #[serde(default)]
    pub clipboard_ignored_apps: Vec<String>,
    #[serde(default = "default_true")]
    pub selection_enabled: bool,
    #[serde(default = "default_true")]
    pub bookmarks_enabled: bool,
    #[serde(default = "default_true")]
    pub browser_tabs_blend_enabled: bool,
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
    #[serde(default)]
    pub translation_style: lumen_domain::translation_prompt::TranslationStyle,
    #[serde(default)]
    pub translation_custom_prompt: String,
    #[serde(default = "default_agent_approval_policy")]
    pub agent_approval_policy: String,
    #[serde(default = "default_agent_thinking_level")]
    pub agent_thinking_level: String,
    #[serde(default)]
    pub agent_provider_id: Option<String>,
    #[serde(default)]
    pub agent_model_override: Option<String>,
    #[serde(default)]
    pub web_search_enabled: bool,
    #[serde(default)]
    pub web_search_provider: String,
    #[serde(default)]
    pub web_search_base_url: String,
    #[serde(default)]
    pub web_search_allow_fetch: bool,
    #[serde(default = "default_true")]
    pub mft_acceleration_enabled: bool,
    #[serde(default = "default_true")]
    pub file_indexing_enabled: bool,
    #[serde(default)]
    pub gemma_semantic_enabled: bool,
    #[serde(default = "default_embedding_backend")]
    pub embedding_backend: String,
    #[serde(default = "default_local_openai_url")]
    pub local_openai_url: String,
    #[serde(default)]
    pub local_openai_model: String,
    #[serde(default)]
    pub allow_lan_http: bool,
    #[serde(default = "default_gemma_mirror")]
    pub gemma_mirror: String,
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub update_channel: UpdateChannel,
    #[serde(default = "default_true")]
    pub explorer_quicklook_enabled: bool,
    #[serde(default)]
    pub explorer_fayt_enabled: bool,
    #[serde(default)]
    pub panel_density: lumen_domain::panel_layout::PanelDensity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub panel_custom_width: Option<u16>,
    #[serde(default)]
    pub show_recent_files: bool,
    #[serde(default)]
    pub saved_panel_positions: BTreeMap<String, SavedPanelPosition>,
    #[serde(default)]
    pub custom_quicklinks: Vec<CustomQuicklink>,
    #[serde(default)]
    pub pinned_apps: Vec<PinnedApp>,
    #[serde(default = "default_true")]
    pub onboarding_completed: bool,
    #[serde(default)]
    pub keybindings: lumen_domain::keybindings::KeybindingOverrides,
}

impl Default for WinSettings {
    fn default() -> Self {
        Self {
            default_file_action: DefaultFileAction::default(),
            folder_aliases: BTreeMap::new(),
            quick_switch_folders: Vec::new(),
            hotkey: HotKeyConfig::default(),
            clipboard_hotkey: None,
            tiling_hotkeys: TilingHotkeysConfig::default(),
            locale: None,
            theme_mode: default_theme_mode(),
            clipboard_enabled: false,
            clipboard_default_migrated: true,
            clipboard_migration_pending: false,
            skip_clip_delete_confirmation: false,
            clipboard_feedback_sound: false,
            clipboard_feedback_hud: false,
            clipboard_hud_default_v17_migrated: true,
            clipboard_limit: DEFAULT_CLIPBOARD_LIMIT,
            clipboard_sensitive_ttl_secs: default_clipboard_sensitive_ttl(),
            clipboard_ignored_apps: Vec::new(),
            selection_enabled: true,
            bookmarks_enabled: true,
            browser_tabs_blend_enabled: true,
            currency_auto_refresh: true,
            scripts_enabled: true,
            scripts_folder: None,
            ai_providers: Vec::new(),
            active_ai_provider_id: None,
            translation_target_lang: default_translation_target_lang(),
            translation_style: lumen_domain::translation_prompt::TranslationStyle::Standard,
            translation_custom_prompt: String::new(),
            agent_approval_policy: default_agent_approval_policy(),
            agent_thinking_level: default_agent_thinking_level(),
            agent_provider_id: None,
            agent_model_override: None,
            web_search_enabled: false,
            web_search_provider: String::new(),
            web_search_base_url: String::new(),
            web_search_allow_fetch: false,
            mft_acceleration_enabled: true,
            file_indexing_enabled: true,
            gemma_semantic_enabled: false,
            embedding_backend: default_embedding_backend(),
            local_openai_url: default_local_openai_url(),
            local_openai_model: String::new(),
            allow_lan_http: false,
            gemma_mirror: default_gemma_mirror(),
            auto_check_updates: true,
            update_channel: UpdateChannel::Stable,
            explorer_quicklook_enabled: true,
            explorer_fayt_enabled: false,
            panel_density: lumen_domain::panel_layout::PanelDensity::Standard,
            panel_custom_width: None,
            show_recent_files: false,
            saved_panel_positions: BTreeMap::new(),
            custom_quicklinks: Vec::new(),
            pinned_apps: Vec::new(),
            onboarding_completed: true,
            keybindings: BTreeMap::new(),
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
            return Ok(Self {
                onboarding_completed: false,
                ..Self::default()
            });
        }
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read settings at {}", path.display()))?;
        let mut loaded: Self = serde_json::from_str(&raw)
            .with_context(|| format!("failed to parse settings at {}", path.display()))?;
        let mut needs_migration_persist = false;
        if !loaded.clipboard_default_migrated {
            loaded.clipboard_default_migrated = true;
            if loaded.clipboard_enabled {
                loaded.clipboard_enabled = false;
                loaded.clipboard_migration_pending = true;
                needs_migration_persist = true;
            }
        }
        if !loaded.clipboard_hud_default_v17_migrated {
            loaded.clipboard_feedback_sound = false;
            loaded.clipboard_feedback_hud = false;
            loaded.clipboard_hud_default_v17_migrated = true;
            needs_migration_persist = true;
        }
        loaded.normalize();
        if needs_migration_persist {
            let _ = loaded.save(path);
        }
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
        if !self.clipboard_hud_default_v17_migrated {
            self.clipboard_feedback_sound = false;
            self.clipboard_feedback_hud = false;
            self.clipboard_hud_default_v17_migrated = true;
        }
        self.panel_custom_width =
            lumen_domain::panel_layout::clamp_custom_width(self.panel_custom_width);
        self.translation_custom_prompt = lumen_domain::translation_prompt::normalize_custom_prompt(
            Some(&self.translation_custom_prompt),
        )
        .unwrap_or_default();
        self.clipboard_limit = clamp_clipboard_limit(self.clipboard_limit);
        self.clipboard_sensitive_ttl_secs =
            lumen_domain::clipboard_policy::normalize_sensitive_ttl_secs(
                self.clipboard_sensitive_ttl_secs,
            );
        self.clipboard_ignored_apps = crate::clipboard::normalize_clipboard_ignored_apps(
            std::mem::take(&mut self.clipboard_ignored_apps),
        );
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
        self.web_search_provider =
            normalize_web_search_provider(&self.web_search_provider).to_string();
        self.web_search_base_url = self
            .web_search_base_url
            .trim()
            .trim_end_matches('/')
            .to_string();

        let mut cleaned_links = Vec::with_capacity(self.custom_quicklinks.len());
        let mut seen_link_keys = std::collections::HashSet::new();
        for mut link in std::mem::take(&mut self.custom_quicklinks) {
            let Some(kw) = normalize_quicklink_keyword(&link.keyword) else {
                continue;
            };
            let Ok(url) = validate_quicklink_url_template(&link.url_template) else {
                continue;
            };
            link.keyword = kw.clone();
            link.url_template = url.clone();
            let trimmed_name = link.name.trim().to_string();
            link.name = if trimmed_name.is_empty() {
                kw.clone()
            } else {
                trimmed_name
            };
            if link.id.trim().is_empty() {
                link.id = next_quicklink_id(&cleaned_links, &link.name, &kw);
            } else {
                link.id = link.id.trim().to_string();
            }
            if seen_link_keys.insert((kw, url)) {
                cleaned_links.push(link);
            }
        }
        self.custom_quicklinks = cleaned_links;

        let mut cleaned_apps = Vec::with_capacity(self.pinned_apps.len());
        let mut seen_app_paths = std::collections::HashSet::new();
        for mut app in std::mem::take(&mut self.pinned_apps) {
            let raw = app.path.to_string_lossy().trim().to_string();
            if raw.is_empty() {
                continue;
            }
            let key = normalize_path_key(&raw);
            if !seen_app_paths.insert(key) {
                continue;
            }
            let trimmed_name = app.name.trim().to_string();
            app.name = if trimmed_name.is_empty() {
                raw.clone()
            } else {
                trimmed_name
            };
            app.path = PathBuf::from(raw);
            cleaned_apps.push(app);
        }
        self.pinned_apps = cleaned_apps;

        if let Some(clip_hk) = self.clipboard_hotkey
            && (!clip_hk.is_valid()
                || clip_hk.is_standalone_win_key()
                || clip_hk.is_double_tap()
                || clip_hk == self.hotkey)
        {
            self.clipboard_hotkey = None;
        }
        let global_chord = lumen_domain::keybindings::parse_global_hotkey_for_conflict(Some(
            &self.hotkey.format_shortcut(),
        ));
        self.keybindings = lumen_domain::keybindings::normalize_overrides(
            lumen_domain::keybindings::Platform::Windows,
            &self.keybindings,
            global_chord,
        );
        if let Some(clip_hk) = self.clipboard_hotkey
            && let Some(clip_chord) = lumen_domain::keybindings::parse_global_hotkey_for_conflict(
                Some(&clip_hk.format_shortcut()),
            )
        {
            self.keybindings = lumen_domain::keybindings::normalize_overrides(
                lumen_domain::keybindings::Platform::Windows,
                &self.keybindings,
                Some(clip_chord),
            );
            if lumen_domain::keybindings::find_panel_conflict_for_global(
                lumen_domain::keybindings::Platform::Windows,
                &self.keybindings,
                clip_chord,
            )
            .is_some()
            {
                self.clipboard_hotkey = None;
            }
        }

        let mut accepted_tiling: Vec<HotKeyConfig> = Vec::new();
        for action in lumen_domain::window_layout::TilingHotkeyAction::ALL {
            let Some(cfg) = self.tiling_hotkeys.get(action) else {
                continue;
            };
            if !cfg.is_valid()
                || cfg.is_standalone_win_key()
                || cfg.is_double_tap()
                || cfg == self.hotkey
                || self.clipboard_hotkey == Some(cfg)
                || accepted_tiling.contains(&cfg)
            {
                self.tiling_hotkeys.set(action, None);
                continue;
            }
            if let Some(tiling_chord) = lumen_domain::keybindings::parse_global_hotkey_for_conflict(
                Some(&cfg.format_shortcut()),
            ) {
                self.keybindings = lumen_domain::keybindings::normalize_overrides(
                    lumen_domain::keybindings::Platform::Windows,
                    &self.keybindings,
                    Some(tiling_chord),
                );
                if lumen_domain::keybindings::find_panel_conflict_for_global(
                    lumen_domain::keybindings::Platform::Windows,
                    &self.keybindings,
                    tiling_chord,
                )
                .is_some()
                {
                    self.tiling_hotkeys.set(action, None);
                    continue;
                }
            }
            accepted_tiling.push(cfg);
        }
    }

    /// Resolves all customizable Windows panel keybindings against `lumen-domain::keybindings`.
    pub fn resolved_keybindings(&self) -> Vec<lumen_domain::keybindings::ResolvedKeybinding> {
        let global_chord = lumen_domain::keybindings::parse_global_hotkey_for_conflict(Some(
            &self.hotkey.format_shortcut(),
        ));
        lumen_domain::keybindings::resolve_all(
            lumen_domain::keybindings::Platform::Windows,
            &self.keybindings,
            global_chord,
        )
    }

    /// Looks up the current formatted shortcut label for a single Windows panel action.
    pub fn keybinding_label(
        &self,
        action: lumen_domain::keybindings::ShortcutActionId,
    ) -> Option<String> {
        let target_id = action.as_str();
        self.resolved_keybindings()
            .into_iter()
            .find(|r| r.action_id == target_id)
            .and_then(|r| r.current_label)
    }

    /// Formats the `?` discovery shortcut legend dynamically from resolved keybindings.
    pub fn format_shortcuts_legend(&self, is_zh: bool) -> String {
        use lumen_domain::keybindings::ShortcutActionId as A;
        let resolved = self.resolved_keybindings();
        let label = |id: A| -> Option<String> {
            resolved
                .iter()
                .find(|r| r.action_id == id.as_str())
                .and_then(|r| r.current_label.clone())
        };
        let mut parts: Vec<String> = Vec::new();
        let preview_key = match label(A::ToggleInlinePreview) {
            Some(k) => format!("Space / {k}"),
            None => "Space".to_string(),
        };
        parts.push(if is_zh {
            format!("{preview_key} 预览")
        } else {
            format!("{preview_key} Preview")
        });
        if let Some(k) = label(A::ToggleContextMenu) {
            parts.push(if is_zh {
                format!("{k} 菜单")
            } else {
                format!("{k} Actions")
            });
        }
        if let Some(k) = label(A::RunAsAdmin) {
            let clean = k.replace('↵', "Enter");
            parts.push(if is_zh {
                format!("{clean} 管理员运行")
            } else {
                format!("{clean} Run as Admin")
            });
        }
        if let Some(k) = label(A::CopyName) {
            parts.push(if is_zh {
                format!("{k} 复制名称")
            } else {
                format!("{k} Copy Name")
            });
        }
        if let Some(k) = label(A::CopyPath) {
            parts.push(if is_zh {
                format!("{k} 复制路径")
            } else {
                format!("{k} Copy Path")
            });
        }
        parts.join(" · ")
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
    /// Explicitly changing clipboard settings also resolves any pending default-off migration notice.
    pub fn set_clipboard_config(&mut self, enabled: bool, limit: usize) {
        self.clipboard_enabled = enabled;
        self.clipboard_limit = clamp_clipboard_limit(limit);
        self.clipboard_default_migrated = true;
        self.clipboard_migration_pending = false;
    }

    /// Updates independent clipboard copy/paste sound and bottom-right HUD feedback toggles.
    pub fn set_clipboard_feedback(&mut self, sound: bool, hud: bool) {
        self.clipboard_feedback_sound = sound;
        self.clipboard_feedback_hud = hud;
        self.clipboard_hud_default_v17_migrated = true;
    }

    /// Resolves authoritative Windows panel layout metrics for the current density & custom width.
    pub fn panel_layout_metrics(&self) -> lumen_domain::panel_layout::PanelLayoutMetrics {
        lumen_domain::panel_layout::PanelLayoutMetrics::for_platform(
            lumen_domain::keybindings::Platform::Windows,
            self.panel_density,
            self.panel_custom_width,
        )
    }

    /// Updates launcher & clipboard density preset and clamped optional width override (`520..=820`).
    pub fn set_panel_layout(
        &mut self,
        density: lumen_domain::panel_layout::PanelDensity,
        custom_width: Option<u16>,
    ) {
        self.panel_density = density;
        self.panel_custom_width = lumen_domain::panel_layout::clamp_custom_width(custom_width);
    }

    /// Updates translation style preset and normalized custom prompt instructions (<= 600 chars).
    pub fn set_translation_prompt_config(
        &mut self,
        style: lumen_domain::translation_prompt::TranslationStyle,
        custom_prompt: &str,
    ) {
        self.translation_style = style;
        self.translation_custom_prompt =
            lumen_domain::translation_prompt::normalize_custom_prompt(Some(custom_prompt))
                .unwrap_or_default();
    }

    /// Updates the normalized, deduplicated list of Windows process names excluded from clipboard capture.
    pub fn set_clipboard_ignored_apps(&mut self, apps: Vec<String>) {
        self.clipboard_ignored_apps = crate::clipboard::normalize_clipboard_ignored_apps(apps);
    }

    /// Resolves the one-time clipboard default-off upgrade migration banner.
    pub fn resolve_clipboard_migration(&mut self, keep_enabled: bool) {
        self.clipboard_default_migrated = true;
        self.clipboard_migration_pending = false;
        self.clipboard_enabled = keep_enabled;
    }

    /// Updates the default translation target language code when non-empty.
    pub fn set_translation_target_lang(&mut self, lang: &str) {
        let trimmed = lang.trim();
        if !trimmed.is_empty() {
            self.translation_target_lang = trimmed.to_string();
        }
    }

    /// Updates persisted Agent Web Search & Fetch settings (non-secret metadata only;
    /// the search API key is stored separately in `SecretStore` under [`WEB_SEARCH_SECRET_KEY`]).
    pub fn set_web_search_config(
        &mut self,
        enabled: bool,
        provider: &str,
        base_url: &str,
        allow_fetch: bool,
    ) {
        self.web_search_enabled = enabled;
        self.web_search_provider = normalize_web_search_provider(provider).to_string();
        self.web_search_base_url = base_url.trim().trim_end_matches('/').to_string();
        self.web_search_allow_fetch = allow_fetch;
    }

    /// Resolves Agent Web Search & Fetch settings against the given DPAPI [`crate::security::SecretStore`].
    pub fn resolved_web_search_config_with_secrets(
        &self,
        secrets: &crate::security::SecretStore,
    ) -> WinWebSearchSettings {
        let provider = normalize_web_search_provider(&self.web_search_provider).to_string();
        let trimmed_url = self.web_search_base_url.trim().trim_end_matches('/');
        let base_url = (!trimmed_url.is_empty()).then(|| trimmed_url.to_string());
        let api_key = secrets
            .get_secret(WEB_SEARCH_SECRET_KEY)
            .ok()
            .flatten()
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());
        WinWebSearchSettings {
            enabled: self.web_search_enabled,
            provider,
            api_key,
            base_url,
            allow_lan_http: self.allow_lan_http,
            allow_web_fetch: self.web_search_enabled && self.web_search_allow_fetch,
        }
    }

    /// Resolves Agent Web Search & Fetch settings using the default per-user/portable `SecretStore`.
    pub fn resolved_web_search_config(&self) -> WinWebSearchSettings {
        let secrets_path = crate::security::SecretStore::default_path();
        match crate::security::SecretStore::load(&secrets_path) {
            Ok(secrets) => self.resolved_web_search_config_with_secrets(&secrets),
            Err(_) => WinWebSearchSettings {
                enabled: self.web_search_enabled,
                provider: normalize_web_search_provider(&self.web_search_provider).to_string(),
                api_key: None,
                base_url: {
                    let u = self.web_search_base_url.trim().trim_end_matches('/');
                    (!u.is_empty()).then(|| u.to_string())
                },
                allow_lan_http: self.allow_lan_http,
                allow_web_fetch: self.web_search_enabled && self.web_search_allow_fetch,
            },
        }
    }

    /// Inserts or updates an AI provider profile and optionally sets it active.
    pub fn upsert_ai_provider(
        &mut self,
        id: Option<&str>,
        name: &str,
        base_url: &str,
        model: &str,
        api_format: Option<&str>,
        set_active: bool,
    ) -> AiProviderConfig {
        let trimmed_id = id.map(str::trim).filter(|s| !s.is_empty());
        let resolved_id = match trimmed_id {
            Some(existing) => existing.to_string(),
            None => self.next_provider_id(name),
        };
        let existing_format = self
            .ai_providers
            .iter()
            .find(|p| p.id == resolved_id)
            .map(|p| p.resolved_api_format())
            .unwrap_or("openai_chat");
        let resolved_format = api_format
            .map(normalize_ai_api_format)
            .unwrap_or(existing_format)
            .to_string();
        let entry = AiProviderConfig {
            id: resolved_id.clone(),
            name: name.trim().to_string(),
            base_url: base_url.trim().trim_end_matches('/').to_string(),
            model: model.trim().to_string(),
            api_format: resolved_format,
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

    /// Inserts or updates a validated custom web quicklink (`https://` or `http://` only).
    pub fn upsert_custom_quicklink(
        &mut self,
        id: Option<&str>,
        name: &str,
        keyword: &str,
        url_template: &str,
        pinned: bool,
    ) -> Result<CustomQuicklink> {
        let norm_kw = normalize_quicklink_keyword(keyword)
            .ok_or_else(|| anyhow::anyhow!("Quicklink keyword must be non-empty without spaces"))?;
        let valid_url = validate_quicklink_url_template(url_template)?;
        let trimmed_name = name.trim();
        let display_name = if trimmed_name.is_empty() {
            norm_kw.clone()
        } else {
            trimmed_name.to_string()
        };

        let existing_id = id.map(str::trim).filter(|s| !s.is_empty());
        if let Some(target_id) = existing_id
            && let Some(pos) = self
                .custom_quicklinks
                .iter()
                .position(|q| q.id == target_id)
        {
            if self
                .custom_quicklinks
                .iter()
                .any(|q| q.id != target_id && q.keyword.eq_ignore_ascii_case(&norm_kw))
            {
                anyhow::bail!("A custom quicklink with keyword '{norm_kw}' already exists");
            }
            let slot = &mut self.custom_quicklinks[pos];
            slot.name = display_name;
            slot.keyword = norm_kw;
            slot.url_template = valid_url;
            slot.pinned = pinned;
            return Ok(slot.clone());
        }

        if self
            .custom_quicklinks
            .iter()
            .any(|q| q.keyword.eq_ignore_ascii_case(&norm_kw))
        {
            anyhow::bail!("A custom quicklink with keyword '{norm_kw}' already exists");
        }

        let resolved_id = existing_id
            .map(str::to_string)
            .unwrap_or_else(|| next_quicklink_id(&self.custom_quicklinks, &display_name, &norm_kw));
        let entry = CustomQuicklink {
            id: resolved_id,
            name: display_name,
            keyword: norm_kw,
            url_template: valid_url,
            pinned,
        };
        self.custom_quicklinks.push(entry.clone());
        Ok(entry)
    }

    /// Deletes a custom web quicklink by `id`.
    pub fn delete_custom_quicklink(&mut self, id: &str) -> bool {
        let before = self.custom_quicklinks.len();
        self.custom_quicklinks.retain(|q| q.id != id);
        self.custom_quicklinks.len() < before
    }

    /// Toggles the `pinned` state of a custom quicklink by `id`.
    pub fn toggle_custom_quicklink_pin(&mut self, id: &str) -> Option<bool> {
        let slot = self.custom_quicklinks.iter_mut().find(|q| q.id == id)?;
        slot.pinned = !slot.pinned;
        Some(slot.pinned)
    }

    /// Pins an application (`name` + `path`) for empty-panel home access.
    pub fn pin_app(&mut self, name: &str, path: PathBuf) -> bool {
        let raw = path.to_string_lossy().trim().to_string();
        if raw.is_empty() {
            return false;
        }
        let target_key = normalize_path_key(&raw);
        let trimmed_name = name.trim();
        let display_name = if trimmed_name.is_empty() {
            raw.clone()
        } else {
            trimmed_name.to_string()
        };
        if let Some(existing) = self
            .pinned_apps
            .iter_mut()
            .find(|app| normalize_path_key(&app.path.to_string_lossy()) == target_key)
        {
            existing.name = display_name;
            existing.path = PathBuf::from(raw);
            return true;
        }
        self.pinned_apps.push(PinnedApp {
            name: display_name,
            path: PathBuf::from(raw),
        });
        true
    }

    /// Unpins an application matching `path`.
    pub fn unpin_app(&mut self, path: &Path) -> bool {
        let target_key = normalize_path_key(&path.to_string_lossy());
        if target_key.is_empty() {
            return false;
        }
        let before = self.pinned_apps.len();
        self.pinned_apps
            .retain(|app| normalize_path_key(&app.path.to_string_lossy()) != target_key);
        self.pinned_apps.len() < before
    }

    /// Returns whether `path` is currently pinned in `pinned_apps`.
    pub fn is_app_pinned(&self, path: &Path) -> bool {
        let target_key = normalize_path_key(&path.to_string_lossy());
        !target_key.is_empty()
            && self
                .pinned_apps
                .iter()
                .any(|app| normalize_path_key(&app.path.to_string_lossy()) == target_key)
    }
}

/// Validates that a custom quicklink URL template uses strictly `https://` or `http://`
/// with a non-empty host and no whitespace, control characters, or HTML delimiters.
pub fn validate_quicklink_url_template(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        anyhow::bail!("Quicklink URL cannot be empty");
    }
    if trimmed
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '<' | '>'))
    {
        anyhow::bail!("Quicklink URL contains invalid whitespace or control characters");
    }
    let lower = trimmed.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .ok_or_else(|| anyhow::anyhow!("Quicklink URL must use https:// or http://"))?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() || host.starts_with('.') {
        anyhow::bail!("Quicklink URL must include a valid host");
    }
    Ok(trimmed.to_string())
}

/// Normalizes a custom quicklink trigger keyword (trimmed, ASCII-lowercased, no spaces).
pub fn normalize_quicklink_keyword(raw: &str) -> Option<String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty()
        || trimmed.len() > 32
        || trimmed
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '/' || c == '\\')
    {
        return None;
    }
    Some(trimmed)
}

fn next_quicklink_id(existing: &[CustomQuicklink], name: &str, keyword: &str) -> String {
    let seed = if keyword.is_empty() { name } else { keyword };
    let slug: String = seed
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
    let prefix = if base.is_empty() { "quicklink" } else { base };
    if !existing.iter().any(|q| q.id == prefix) {
        return prefix.to_string();
    }
    let mut idx = 2usize;
    loop {
        let candidate = format!("{prefix}-{idx}");
        if !existing.iter().any(|q| q.id == candidate) {
            return candidate;
        }
        idx += 1;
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
        let expected_fresh = WinSettings {
            onboarding_completed: false,
            ..WinSettings::default()
        };
        assert_eq!(loaded, expected_fresh);
        assert!(!loaded.onboarding_completed);

        // Existing legacy settings.json without `onboarding_completed` must keep onboarding skipped.
        let legacy_path = dir.join("legacy-settings.json");
        std::fs::create_dir_all(&dir).expect("create temp dir");
        std::fs::write(&legacy_path, "{}").expect("write legacy settings");
        let upgraded = WinSettings::load(&legacy_path).expect("legacy json loads");
        assert!(upgraded.onboarding_completed);
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(loaded.default_file_action, DefaultFileAction::Open);
        assert!(loaded.folder_aliases.is_empty());
        assert!(loaded.quick_switch_folders.is_empty());
        assert_eq!(loaded.hotkey, HotKeyConfig::default());
        assert_eq!(loaded.theme_mode, "system");
        assert!(!loaded.clipboard_enabled);
        assert!(loaded.clipboard_default_migrated);
        assert!(!loaded.clipboard_migration_pending);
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
        assert!(!loaded.clipboard_enabled);
        assert!(loaded.clipboard_default_migrated);
        assert!(!loaded.clipboard_migration_pending);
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
            None,
            true,
        );
        assert_eq!(p1.id, "openai");
        assert_eq!(p1.base_url, "https://api.openai.com/v1");
        assert_eq!(p1.resolved_api_format(), "openai_chat");
        assert_eq!(
            clamped.active_ai_provider().map(|p| p.id.as_str()),
            Some("openai")
        );

        let p2 = clamped.upsert_ai_provider(
            None,
            "OpenAI",
            "http://127.0.0.1:11434/v1",
            "qwen2.5",
            Some("anthropic_messages"),
            false,
        );
        assert_eq!(p2.id, "openai-2");
        assert_eq!(p2.resolved_api_format(), "anthropic_messages");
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

    #[test]
    fn saved_panel_positions_default_empty_and_roundtrip_per_monitor() {
        assert!(WinSettings::default().saved_panel_positions.is_empty());

        let dir = unique_temp_dir("panel-positions");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");

        fs::write(&path, r#"{"theme_mode":"dark"}"#).unwrap();
        let mut loaded = WinSettings::load(&path).expect("load legacy without positions");
        assert!(loaded.saved_panel_positions.is_empty());

        loaded.saved_panel_positions.insert(
            r"display:\\.\DISPLAY1".to_string(),
            SavedPanelPosition::legacy(240, 180),
        );
        loaded.saved_panel_positions.insert(
            r"display:\\.\DISPLAY2".to_string(),
            SavedPanelPosition::legacy(2100, 140),
        );
        loaded.save(&path).expect("save panel positions");

        let reloaded = WinSettings::load(&path).expect("reload panel positions");
        assert_eq!(reloaded.saved_panel_positions.len(), 2);
        assert_eq!(
            reloaded.saved_panel_positions.get(r"display:\\.\DISPLAY1"),
            Some(&SavedPanelPosition::legacy(240, 180))
        );
        assert_eq!(
            reloaded.saved_panel_positions.get(r"display:\\.\DISPLAY2"),
            Some(&SavedPanelPosition::legacy(2100, 140))
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn saved_panel_position_supports_legacy_json_and_negative_dpi_anchors() {
        let legacy: SavedPanelPosition = serde_json::from_str(r#"{"x":240,"y":180}"#).unwrap();
        assert_eq!(legacy, SavedPanelPosition::legacy(240, 180));
        assert_eq!(
            legacy.resolve_phys_origin((0, 0, 1920, 1080), 144),
            (240, 180)
        );

        // Secondary monitor to the left with negative coordinates at 150% DPI (144).
        let work_left_150 = (-1920, -200, 0, 880);
        let anchor = SavedPanelPosition::from_work_area(
            -1620, // +300px = +200 DIP from work.left
            -50,   // +150px = +100 DIP from work.top
            work_left_150,
            144,
            Some(r"display:\\.\DISPLAY2".to_string()),
        );
        assert_eq!(anchor.anchor_x_dip, Some(200));
        assert_eq!(anchor.anchor_y_dip, Some(100));
        assert_eq!(anchor.anchor_dpi, Some(144));
        assert_eq!(anchor.resolve_phys_origin(work_left_150, 144), (-1620, -50));
        // Same monitor switched to 100% DPI (96) preserves logical DIP offsets!
        assert_eq!(anchor.resolve_phys_origin(work_left_150, 96), (-1720, -100));
        // Switched to 200% DPI (192) doubles logical DIP offsets!
        assert_eq!(anchor.resolve_phys_origin(work_left_150, 192), (-1520, 0));
    }

    #[test]
    fn custom_quicklinks_validate_schemes_crud_and_pinned_apps_roundtrip() {
        for bad in [
            "",
            "   ",
            "javascript:alert(1)",
            "file:///C:/Windows/win.ini",
            "cmd:/c calc",
            "ms-msdt:id PCWDiagnostic",
            "https://",
            "https://.invalid",
            "https://example.com/q?a=1 2",
            "https://example.com/\nfoo",
        ] {
            assert!(
                validate_quicklink_url_template(bad).is_err(),
                "expected rejection for `{bad}`"
            );
        }

        assert_eq!(
            validate_quicklink_url_template("  https://docs.rs/releases/latest?q={query}  ")
                .unwrap(),
            "https://docs.rs/releases/latest?q={query}"
        );
        assert_eq!(
            validate_quicklink_url_template("http://localhost:3000/items/{query}").unwrap(),
            "http://localhost:3000/items/{query}"
        );

        let dir = unique_temp_dir("custom-quicklinks-pins");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");

        let mut settings = WinSettings::default();
        let created = settings
            .upsert_custom_quicklink(
                None,
                "Rust Docs",
                " RS ",
                "https://docs.rs/releases/latest?q={query}",
                true,
            )
            .expect("create quicklink");
        assert_eq!(created.keyword, "rs");
        assert!(created.pinned);

        assert!(
            settings
                .upsert_custom_quicklink(None, "Duplicate", "rs", "https://example.com", false)
                .is_err()
        );
        assert!(
            settings
                .upsert_custom_quicklink(None, "Evil", "bad", "javascript:alert(1)", false)
                .is_err()
        );

        assert_eq!(
            settings.toggle_custom_quicklink_pin(&created.id),
            Some(false)
        );
        assert!(!settings.custom_quicklinks[0].pinned);
        assert_eq!(
            settings.toggle_custom_quicklink_pin(&created.id),
            Some(true)
        );

        assert!(settings.pin_app("Notepad", PathBuf::from(r"C:\Windows\System32\notepad.exe")));
        assert!(settings.pin_app(
            "Notepad Updated",
            PathBuf::from("c:/windows/system32/notepad.exe/")
        ));
        assert_eq!(settings.pinned_apps.len(), 1);
        assert_eq!(settings.pinned_apps[0].name, "Notepad Updated");
        assert!(settings.is_app_pinned(Path::new(r"C:\Windows\System32\notepad.exe")));

        settings.save(&path).expect("save quicklinks and pins");
        let mut reloaded = WinSettings::load(&path).expect("reload quicklinks and pins");
        assert_eq!(reloaded.custom_quicklinks.len(), 1);
        assert_eq!(reloaded.custom_quicklinks[0].keyword, "rs");
        assert_eq!(reloaded.pinned_apps.len(), 1);
        assert!(reloaded.unpin_app(Path::new(r"C:\Windows\System32\notepad.exe")));
        assert!(reloaded.pinned_apps.is_empty());
        assert!(reloaded.delete_custom_quicklink(&created.id));
        assert!(reloaded.custom_quicklinks.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clipboard_default_off_and_one_time_upgrade_migration_matrix() {
        let dir = unique_temp_dir("clipboard-migration");
        fs::create_dir_all(&dir).unwrap();

        // 1. Fresh install (settings.json missing): default off, migrated=true, pending=false.
        let fresh_path = dir.join("fresh-settings.json");
        let fresh = WinSettings::load(&fresh_path).expect("fresh load");
        assert!(!fresh.clipboard_enabled);
        assert!(fresh.clipboard_default_migrated);
        assert!(!fresh.clipboard_migration_pending);
        assert!(!fresh_path.exists());

        // 2. Legacy JSON missing clipboard_enabled & clipboard_default_migrated: defaults off, no banner.
        let missing_field_path = dir.join("legacy-missing.json");
        fs::write(&missing_field_path, r#"{"theme_mode":"dark"}"#).unwrap();
        let legacy_missing = WinSettings::load(&missing_field_path).expect("legacy missing load");
        assert!(!legacy_missing.clipboard_enabled);
        assert!(legacy_missing.clipboard_default_migrated);
        assert!(!legacy_missing.clipboard_migration_pending);

        // 3. Legacy v0.11.0 JSON with "clipboard_enabled": true and missing clipboard_default_migrated:
        //    flips to disabled, sets pending banner, persists once, and NEVER touches clipboard-history.json.
        let upgrade_dir = dir.join("v011-upgrade");
        fs::create_dir_all(&upgrade_dir).unwrap();
        let upgrade_settings_path = upgrade_dir.join("windows-settings.json");
        let upgrade_history_path = upgrade_dir.join("clipboard-history.json");
        let existing_history =
            r#"{"items":[{"id":"legacy-1","kind":"text","text":"keep me","captured_at_ms":42}]}"#;
        fs::write(&upgrade_history_path, existing_history).unwrap();
        fs::write(
            &upgrade_settings_path,
            r#"{"clipboard_enabled":true,"clipboard_limit":150}"#,
        )
        .unwrap();

        let migrated = WinSettings::load(&upgrade_settings_path).expect("v0.11.0 upgrade load");
        assert!(!migrated.clipboard_enabled);
        assert!(migrated.clipboard_default_migrated);
        assert!(migrated.clipboard_migration_pending);
        assert_eq!(migrated.clipboard_limit, 150);

        // Updated settings persisted immediately on disk, and clipboard-history.json untouched.
        let persisted_raw = fs::read_to_string(&upgrade_settings_path).unwrap();
        let persisted_val: serde_json::Value = serde_json::from_str(&persisted_raw).unwrap();
        assert_eq!(persisted_val["clipboard_enabled"], false);
        assert_eq!(persisted_val["clipboard_default_migrated"], true);
        assert_eq!(persisted_val["clipboard_migration_pending"], true);
        assert_eq!(
            fs::read_to_string(&upgrade_history_path).unwrap(),
            existing_history
        );

        // Reloading before user resolves keeps pending=true & enabled=false without re-migrating.
        let reloaded_pending = WinSettings::load(&upgrade_settings_path).expect("reload pending");
        assert!(!reloaded_pending.clipboard_enabled);
        assert!(reloaded_pending.clipboard_default_migrated);
        assert!(reloaded_pending.clipboard_migration_pending);

        // Resolving with keep_enabled=true persists cleanly and never re-triggers migration.
        let mut resolved = reloaded_pending;
        resolved.resolve_clipboard_migration(true);
        resolved.save(&upgrade_settings_path).unwrap();
        let after_keep = WinSettings::load(&upgrade_settings_path).expect("reload after keep");
        assert!(after_keep.clipboard_enabled);
        assert!(after_keep.clipboard_default_migrated);
        assert!(!after_keep.clipboard_migration_pending);

        // Explicit set_clipboard_config also clears clipboard_migration_pending.
        let mut via_toggle = WinSettings {
            clipboard_enabled: false,
            clipboard_default_migrated: true,
            clipboard_migration_pending: true,
            ..WinSettings::default()
        };
        via_toggle.set_clipboard_config(true, 300);
        assert!(via_toggle.clipboard_enabled);
        assert!(!via_toggle.clipboard_migration_pending);
        assert_eq!(via_toggle.clipboard_limit, 300);

        // 4. Portable directory mode resolves `<exe_dir>/data` and runs the exact same defaults & migration.
        let portable_exe_dir = dir.join("portable-app");
        fs::create_dir_all(&portable_exe_dir).unwrap();
        fs::write(portable_exe_dir.join("portable.flag"), b"").unwrap();
        let portable_data_dir = crate::paths::resolve_data_dir_for(Some(&portable_exe_dir));
        assert_eq!(portable_data_dir, portable_exe_dir.join("data"));
        let portable_settings_path = portable_data_dir.join("windows-settings.json");
        let portable_fresh = WinSettings::load(&portable_settings_path).expect("portable fresh");
        assert!(!portable_fresh.clipboard_enabled);
        assert!(portable_fresh.clipboard_default_migrated);
        assert!(!portable_fresh.clipboard_migration_pending);

        fs::create_dir_all(&portable_data_dir).unwrap();
        fs::write(&portable_settings_path, r#"{"clipboard_enabled":true}"#).unwrap();
        let portable_migrated =
            WinSettings::load(&portable_settings_path).expect("portable upgrade");
        assert!(!portable_migrated.clipboard_enabled);
        assert!(portable_migrated.clipboard_default_migrated);
        assert!(portable_migrated.clipboard_migration_pending);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clipboard_hotkey_roundtrip_legacy_compat_and_normalization() {
        let dir =
            std::env::temp_dir().join(format!("lumen-win-clip-hk-settings-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // 1. Legacy JSON without `clipboard_hotkey` defaults cleanly to None.
        let legacy_path = dir.join("legacy.json");
        fs::write(&legacy_path, r#"{"theme_mode":"dark"}"#).unwrap();
        let legacy = WinSettings::load(&legacy_path).expect("legacy load");
        assert_eq!(legacy.clipboard_hotkey, None);

        // 2. Roundtrip persistence with valid clipboard_hotkey.
        let rt_path = dir.join("roundtrip.json");
        let clip_hk = HotKeyConfig::parse("Ctrl+Shift+V").unwrap();
        let settings = WinSettings {
            clipboard_hotkey: Some(clip_hk),
            ..WinSettings::default()
        };
        settings.save(&rt_path).expect("save settings");
        let loaded = WinSettings::load(&rt_path).expect("reload settings");
        assert_eq!(loaded.clipboard_hotkey, Some(clip_hk));

        // 3. Normalization drops standalone Win or collision with main hotkey.
        let mut collided = WinSettings {
            clipboard_hotkey: Some(WinSettings::default().hotkey),
            ..WinSettings::default()
        };
        collided.normalize();
        assert_eq!(collided.clipboard_hotkey, None);

        let mut bare_win = WinSettings {
            clipboard_hotkey: HotKeyConfig::parse("Win"),
            ..WinSettings::default()
        };
        bare_win.normalize();
        assert_eq!(bare_win.clipboard_hotkey, None);

        // 4. Normalization resolves panel keybinding collisions with clipboard_hotkey:
        //    - custom panel override colliding with clipboard_hotkey is dropped, keeping clipboard_hotkey
        let mut custom_panel_collision = WinSettings {
            clipboard_hotkey: HotKeyConfig::parse("Ctrl+Shift+V"),
            keybindings: BTreeMap::from([(
                "panel.toggle_inline_preview".to_string(),
                Some("Ctrl+Shift+V".to_string()),
            )]),
            ..WinSettings::default()
        };
        custom_panel_collision.normalize();
        assert_eq!(
            custom_panel_collision.clipboard_hotkey,
            HotKeyConfig::parse("Ctrl+Shift+V")
        );
        assert!(
            !custom_panel_collision
                .keybindings
                .contains_key("panel.toggle_inline_preview"),
            "colliding custom panel override must be dropped"
        );

        //    - untouched default panel chord (Ctrl+Y) colliding with clipboard_hotkey drops clipboard_hotkey
        let mut default_panel_collision = WinSettings {
            clipboard_hotkey: HotKeyConfig::parse("Ctrl+Y"),
            ..WinSettings::default()
        };
        default_panel_collision.normalize();
        assert_eq!(default_panel_collision.clipboard_hotkey, None);

        //    - clipboard_hotkey on Ctrl+Y is preserved when the panel action was explicitly unbound
        let mut unbound_panel_ok = WinSettings {
            clipboard_hotkey: HotKeyConfig::parse("Ctrl+Y"),
            keybindings: BTreeMap::from([("panel.toggle_inline_preview".to_string(), None)]),
            ..WinSettings::default()
        };
        unbound_panel_ok.normalize();
        assert_eq!(
            unbound_panel_ok.clipboard_hotkey,
            HotKeyConfig::parse("Ctrl+Y")
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn allow_lan_http_and_double_tap_hotkey_defaults_and_roundtrip() {
        let dir =
            std::env::temp_dir().join(format!("lumen-win-lan-dt-settings-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // 1. Default and legacy JSON without `allow_lan_http` default safely to false.
        assert!(!WinSettings::default().allow_lan_http);
        let legacy_path = dir.join("legacy.json");
        fs::write(&legacy_path, r#"{"hotkey":{"modifiers":1,"vk":32}}"#).unwrap();
        let legacy = WinSettings::load(&legacy_path).expect("load legacy settings");
        assert!(!legacy.allow_lan_http);
        assert_eq!(legacy.hotkey, HotKeyConfig::default());

        // 2. Opt-in `allow_lan_http = true` and `Double+Ctrl` hotkey persist & reload cleanly.
        let path = dir.join("lan-dt.json");
        let dt_hk = HotKeyConfig::parse("Double+Ctrl").expect("parse Double+Ctrl");
        let settings = WinSettings {
            allow_lan_http: true,
            hotkey: dt_hk,
            clipboard_hotkey: HotKeyConfig::parse("Double+Alt"),
            ..WinSettings::default()
        };
        settings.save(&path).expect("save settings");
        let loaded = WinSettings::load(&path).expect("reload settings");
        assert!(loaded.allow_lan_http);
        assert_eq!(loaded.hotkey, dt_hk);
        assert_eq!(loaded.hotkey.format_shortcut(), "Double+Ctrl");
        assert_eq!(
            loaded.clipboard_hotkey, None,
            "double-tap must be stripped from clipboard_hotkey during normalize()"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_indexing_enabled_defaults_legacy_compat_and_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "lumen-win-file-indexing-settings-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // 1. Default and legacy JSON without `file_indexing_enabled` default to true.
        assert!(WinSettings::default().file_indexing_enabled);
        let legacy_path = dir.join("legacy.json");
        fs::write(&legacy_path, r#"{"bookmarks_enabled":false}"#).unwrap();
        let legacy = WinSettings::load(&legacy_path).expect("load legacy settings");
        assert!(legacy.file_indexing_enabled);
        assert!(!legacy.bookmarks_enabled);

        // 2. Explicit `false` persists and reloads cleanly.
        let path = dir.join("disabled.json");
        let settings = WinSettings {
            file_indexing_enabled: false,
            ..WinSettings::default()
        };
        settings.save(&path).expect("save settings");
        let loaded = WinSettings::load(&path).expect("reload settings");
        assert!(!loaded.file_indexing_enabled);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clipboard_ignored_apps_defaults_normalizes_and_persists_json() {
        let dir = std::env::temp_dir().join(format!(
            "lumen-win-clipboard-ignored-apps-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // 1. Default and legacy JSON without `clipboard_ignored_apps` default to empty.
        assert!(WinSettings::default().clipboard_ignored_apps.is_empty());
        let legacy_path = dir.join("legacy.json");
        fs::write(&legacy_path, r#"{"clipboard_enabled":true}"#).unwrap();
        let legacy = WinSettings::load(&legacy_path).expect("load legacy settings");
        assert!(legacy.clipboard_ignored_apps.is_empty());

        // 2. Setter normalizes path prefixes, case, whitespace, `.exe`, and deduplicates.
        let path = dir.join("ignored.json");
        let mut settings = WinSettings::default();
        settings.set_clipboard_ignored_apps(vec![
            r"  C:\Program Files\1Password\1Password.EXE  ".to_string(),
            "1password".to_string(),
            "KeePassXC.exe".to_string(),
            "   ".to_string(),
            ".exe".to_string(),
        ]);
        assert_eq!(
            settings.clipboard_ignored_apps,
            vec!["1password", "keepassxc"]
        );

        settings.save(&path).expect("save settings");
        let loaded = WinSettings::load(&path).expect("reload settings");
        assert_eq!(
            loaded.clipboard_ignored_apps,
            vec!["1password", "keepassxc"]
        );

        // 3. Unnormalized values in JSON on disk are normalized during load().
        let raw_path = dir.join("raw.json");
        fs::write(
            &raw_path,
            r#"{"clipboard_ignored_apps":["  Bitwarden.EXE ","bitwarden","C:\\Tools\\Secret.exe"]}"#,
        )
        .unwrap();
        let normalized = WinSettings::load(&raw_path).expect("load raw settings");
        assert_eq!(
            normalized.clipboard_ignored_apps,
            vec!["bitwarden", "secret"]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn web_search_settings_default_off_persist_and_redact_secrets() {
        let dir = unique_temp_dir("web-search");
        let settings_path = dir.join("settings.json");
        let secrets_path = dir.join("secrets.json");

        // 1. Privacy opt-in default: enabled and allow_fetch are strictly false.
        let fresh = WinSettings::default();
        assert!(!fresh.web_search_enabled);
        assert_eq!(fresh.web_search_provider, "");
        assert_eq!(fresh.web_search_base_url, "");
        assert!(!fresh.web_search_allow_fetch);

        let fresh_resolved = WinWebSearchSettings::default();
        assert!(!fresh_resolved.enabled);
        assert!(!fresh_resolved.allow_web_fetch);
        assert_eq!(fresh_resolved.api_key, None);

        // 2. Configure provider + DPAPI secret; verify zero plaintext secret in settings.json,
        // secrets.json, serialized WinWebSearchSettings JSON, or Debug output.
        let mut settings = WinSettings {
            allow_lan_http: true,
            ..WinSettings::default()
        };
        settings.set_web_search_config(true, "  Tavily ", "https://api.tavily.com/search/  ", true);
        assert!(settings.web_search_enabled);
        assert_eq!(settings.web_search_provider, "tavily");
        assert_eq!(
            settings.web_search_base_url,
            "https://api.tavily.com/search"
        );
        assert!(settings.web_search_allow_fetch);

        let raw_secret = "tvly-super-secret-search-key-98765";
        let mut secrets = crate::security::SecretStore::load(&secrets_path).expect("load secrets");
        secrets
            .set_secret(WEB_SEARCH_SECRET_KEY, raw_secret)
            .expect("store encrypted search api key");

        settings.save(&settings_path).expect("save settings");
        let settings_disk = fs::read_to_string(&settings_path).expect("read settings.json");
        let secrets_disk = fs::read_to_string(&secrets_path).expect("read secrets.json");
        assert!(
            !settings_disk.contains(raw_secret),
            "plaintext search key must never appear in settings.json"
        );
        assert!(
            !secrets_disk.contains(raw_secret),
            "plaintext search key must never appear in secrets.json"
        );

        let reloaded = WinSettings::load(&settings_path).expect("reload settings");
        let resolved = reloaded.resolved_web_search_config_with_secrets(&secrets);
        assert!(resolved.enabled);
        assert_eq!(resolved.provider, "tavily");
        assert_eq!(resolved.api_key.as_deref(), Some(raw_secret));
        assert_eq!(
            resolved.base_url.as_deref(),
            Some("https://api.tavily.com/search")
        );
        assert!(resolved.allow_lan_http);
        assert!(resolved.allow_web_fetch);

        // Debug and JSON serialization of WinWebSearchSettings must redact/omit `api_key`.
        let debug_str = format!("{resolved:?}");
        assert!(!debug_str.contains(raw_secret));
        assert!(debug_str.contains("<redacted>"));
        let resolved_json = serde_json::to_string(&resolved).expect("serialize resolved");
        assert!(!resolved_json.contains(raw_secret));
        assert!(!resolved_json.contains("api_key"));

        // Unknown provider normalizes cleanly to "" and disabled state forces allow_web_fetch = false.
        let mut invalid = WinSettings {
            web_search_enabled: false,
            web_search_provider: "unknown_engine".to_string(),
            web_search_allow_fetch: true,
            ..WinSettings::default()
        };
        invalid.normalize();
        assert_eq!(invalid.web_search_provider, "");
        let disabled_resolved = invalid.resolved_web_search_config_with_secrets(&secrets);
        assert!(!disabled_resolved.enabled);
        assert!(!disabled_resolved.allow_web_fetch);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clipboard_feedback_sound_and_hud_default_false_and_v17_migrates_once() {
        let dir = unique_temp_dir("clipboard-feedback");
        fs::create_dir_all(&dir).expect("create temp dir");

        let fresh = WinSettings::default();
        assert!(!fresh.clipboard_feedback_sound);
        assert!(!fresh.clipboard_feedback_hud);
        assert!(fresh.clipboard_hud_default_v17_migrated);

        // Legacy v0.16.0 JSON with sound & HUD true and no migration flag
        // gently migrates both to `false` once and persists the migration flag.
        let legacy_path = dir.join("legacy.json");
        fs::write(
            &legacy_path,
            r#"{"clipboard_enabled":true,"clipboard_feedback_sound":true,"clipboard_feedback_hud":true}"#,
        )
        .expect("write legacy json");
        let upgraded = WinSettings::load(&legacy_path).expect("load legacy json");
        assert!(!upgraded.clipboard_feedback_sound);
        assert!(!upgraded.clipboard_feedback_hud);
        assert!(upgraded.clipboard_hud_default_v17_migrated);

        // If the user explicitly opts back into sound or HUD after migration, it persists forever.
        let mut opted_back_in = upgraded;
        opted_back_in.set_clipboard_feedback(false, true);
        opted_back_in.save(&legacy_path).expect("save opt-in");
        let loaded_1 = WinSettings::load(&legacy_path).expect("reload opt-in");
        assert!(!loaded_1.clipboard_feedback_sound);
        assert!(loaded_1.clipboard_feedback_hud);
        assert!(loaded_1.clipboard_hud_default_v17_migrated);

        opted_back_in.set_clipboard_feedback(true, false);
        opted_back_in.save(&legacy_path).expect("save sound=true");
        let loaded_2 = WinSettings::load(&legacy_path).expect("load sound=true");
        assert!(loaded_2.clipboard_feedback_sound);
        assert!(!loaded_2.clipboard_feedback_hud);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn panel_layout_fayt_and_translation_prompt_settings_default_clamp_and_roundtrip() {
        use lumen_domain::panel_layout::{
            MAX_CUSTOM_PANEL_WIDTH, MIN_CUSTOM_PANEL_WIDTH, PanelDensity,
        };
        use lumen_domain::translation_prompt::{MAX_CUSTOM_PROMPT_CHARS, TranslationStyle};

        let dir = unique_temp_dir("v17-settings");
        fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("settings.json");

        let fresh = WinSettings::default();
        assert_eq!(fresh.panel_density, PanelDensity::Standard);
        assert_eq!(fresh.panel_custom_width, None);
        assert!(!fresh.explorer_fayt_enabled);
        assert_eq!(fresh.translation_style, TranslationStyle::Standard);
        assert!(fresh.translation_custom_prompt.is_empty());

        let mut custom = fresh;
        custom.set_panel_layout(PanelDensity::Compact, Some(300));
        assert_eq!(custom.panel_custom_width, Some(MIN_CUSTOM_PANEL_WIDTH));
        custom.set_panel_layout(PanelDensity::Compact, Some(999));
        assert_eq!(custom.panel_custom_width, Some(MAX_CUSTOM_PANEL_WIDTH));
        custom.set_panel_layout(PanelDensity::Compact, Some(600));
        custom.explorer_fayt_enabled = true;
        custom.set_translation_prompt_config(
            TranslationStyle::Technical,
            &format!("  {}  ", "译".repeat(MAX_CUSTOM_PROMPT_CHARS + 20)),
        );
        assert_eq!(
            custom.translation_custom_prompt.chars().count(),
            MAX_CUSTOM_PROMPT_CHARS
        );
        custom.save(&path).expect("save v17 settings");

        let reloaded = WinSettings::load(&path).expect("reload v17 settings");
        assert_eq!(reloaded.panel_density, PanelDensity::Compact);
        assert_eq!(reloaded.panel_custom_width, Some(600));
        assert!(reloaded.explorer_fayt_enabled);
        assert_eq!(reloaded.translation_style, TranslationStyle::Technical);
        assert_eq!(
            reloaded.translation_custom_prompt.chars().count(),
            MAX_CUSTOM_PROMPT_CHARS
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tiling_hotkeys_sensitive_ttl_and_browser_tabs_blend_defaults_legacy_and_conflict_norm() {
        use lumen_domain::window_layout::TilingHotkeyAction;

        let dir = unique_temp_dir("rc2-settings");
        fs::create_dir_all(&dir).expect("create temp dir");

        // 1. Fresh defaults: all 6 tiling hotkeys OFF (None), TTL = 90s, browser tab blend = true.
        let fresh = WinSettings::default();
        assert!(fresh.tiling_hotkeys.is_empty());
        for action in TilingHotkeyAction::ALL {
            assert_eq!(fresh.tiling_hotkeys.get(action), None);
        }
        assert_eq!(fresh.clipboard_sensitive_ttl_secs, 90);
        assert!(fresh.browser_tabs_blend_enabled);

        // Empty tiling_hotkeys is omitted from serialized JSON.
        let fresh_json = serde_json::to_string(&fresh).expect("serialize fresh");
        assert!(!fresh_json.contains("\"tiling_hotkeys\""));

        // 2. Legacy settings.json missing all 3 fields upgrades cleanly with safe defaults.
        let legacy_path = dir.join("legacy.json");
        fs::write(&legacy_path, r#"{"theme_mode":"light"}"#).expect("write legacy");
        let upgraded = WinSettings::load(&legacy_path).expect("load legacy");
        assert!(upgraded.tiling_hotkeys.is_empty());
        assert_eq!(upgraded.clipboard_sensitive_ttl_secs, 90);
        assert!(upgraded.browser_tabs_blend_enabled);

        // 3. TTL clamping + hotkey conflict normalization (main, clipboard, and sibling duplicates).
        let main_hk = HotKeyConfig::default(); // Alt+Space
        let clip_hk = HotKeyConfig {
            modifiers: crate::hotkey::MOD_CONTROL | crate::hotkey::MOD_SHIFT,
            vk: u32::from(b'V'),
            double_tap: None,
        };
        let valid_left = HotKeyConfig {
            modifiers: crate::hotkey::MOD_CONTROL | crate::hotkey::MOD_ALT,
            vk: 0x25, // Left Arrow
            double_tap: None,
        };
        let mut custom = WinSettings {
            hotkey: main_hk,
            clipboard_hotkey: Some(clip_hk),
            clipboard_sensitive_ttl_secs: 45,
            browser_tabs_blend_enabled: false,
            ..WinSettings::default()
        };
        custom
            .tiling_hotkeys
            .set(TilingHotkeyAction::LeftHalf, Some(valid_left));
        custom
            .tiling_hotkeys
            .set(TilingHotkeyAction::RightHalf, Some(valid_left)); // duplicate of LeftHalf
        custom
            .tiling_hotkeys
            .set(TilingHotkeyAction::Swap, Some(main_hk)); // collides with main hotkey
        custom
            .tiling_hotkeys
            .set(TilingHotkeyAction::Rotate, Some(clip_hk)); // collides with clipboard hotkey

        let custom_path = dir.join("custom.json");
        custom.save(&custom_path).expect("save custom");
        let reloaded = WinSettings::load(&custom_path).expect("reload custom");
        assert_eq!(reloaded.clipboard_sensitive_ttl_secs, 60);
        assert!(!reloaded.browser_tabs_blend_enabled);
        assert_eq!(
            reloaded.tiling_hotkeys.get(TilingHotkeyAction::LeftHalf),
            Some(valid_left)
        );
        assert_eq!(
            reloaded.tiling_hotkeys.get(TilingHotkeyAction::RightHalf),
            None
        );
        assert_eq!(reloaded.tiling_hotkeys.get(TilingHotkeyAction::Swap), None);
        assert_eq!(
            reloaded.tiling_hotkeys.get(TilingHotkeyAction::Rotate),
            None
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
