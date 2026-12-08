//! Win32 panel window lifecycle, DPI positioning, and host message loop.

use crate::actions::{
    ActionOutcome, activate_result_localized, build_context_actions_for_locale_with_pin,
    build_open_in_ai_submenu_for_locale, execute_action_localized, extract_copy_name,
    format_copied_toast,
};
use crate::apps::AppCatalog;
use crate::bookmarks::BookmarkLibrary;
use crate::clipboard::{
    ClipboardHistoryItem, ClipboardHistoryStore, ClipboardTracker, MAX_IMAGE_PNG_BYTES,
    clipboard_image_mime_for_path,
};
use crate::currency::CurrencyRateStore;
use crate::engine::{EmbeddingRuntimeConfig, EngineHandle};
use crate::frecency::FrecencyStore;
use crate::gemma_runtime::{
    GemmaHomeStatus, HardwareCapability, OfflineGemmaImportKind, Sha256,
    detect_hardware_capability, inspect_gemma_home,
};
use crate::hotkey::{HotKeyConfig, HotKeyStatus};
use crate::icons::FileIconCache;
use crate::mft::{
    MftAccessState, MftScanOutcome, NtfsVolumeInfo, detect_ntfs_volumes, enumerate_ntfs_mft,
    parse_usn_enum_buffer,
};
use crate::preview::{
    HydrationEvent, PreviewOutcome, PreviewResourceRegistry, hydrate_with_driver,
    is_allowed_webview_url, is_path_cloud_placeholder_or_disallowed, preview_xlsx_via_ffi,
    render_preview, render_preview_with_synthetic_attrs,
    unsupported_quicklook_preview_reason_localized,
};
use crate::protocol::{
    ContentScopePreviewView, ContextActionItem, ExternalVolumeView, FileDiagnosisView,
    FileDialogBanner, HostToUi, HotKeyStatusView, ImageOcrStatusView, IndexScopeView,
    LocalGemmaStatusView, MftStatusView, MftVolumeView, OverlayState, PanelGeometry, PinnedAppView,
    PreviewUiState, QuickSwitchFolder, RagCitationView, ResultKind, ResultRow, ScopeBreadcrumb,
    ScriptOutputView, SettingsSnapshot, TranslationProviderView, TranslationStateView, UiToHost,
    UpdateStatusView,
};
use crate::quick_switch::{
    DialogAdapter, DialogContext, DialogKind, SwitchOutcome, open_explorer_folders,
};
use crate::scripts::{ScriptCatalog, ScriptEntry, ScriptMode};
use crate::search::{
    QueryState, SearchEvalOptions, SearchServices, evaluate_search, evaluate_search_with_options,
    frecency_key_for_row, plan_lane2_query, resolve_translation_target_lang,
};
use crate::security::SecretStore;
use crate::selection::{
    CapturedContext, SelectionAdapter, SelectionProbe, capture_context_with_fallback,
};
use crate::settings::{
    SavedPanelPosition, UpdateChannel, WinSettings, get_launch_at_login,
    normalize_quicklink_keyword, validate_quicklink_url_template,
};
use crate::snippets::{SnippetLibrary, expand_template_now};
#[cfg(windows)]
use crate::translation::stream_prompt_grounded;
use crate::translation::{stream_prompt, validate_endpoint};
use crate::updater::{
    UpdateCheckOutcome, WindowsReleaseManifest, is_newer_version, localize_updater_error,
    localized_update_status_message, parse_release_manifest, verify_file_sha256,
};
use crate::webview::{PREVIEW_ORIGIN, UI_ORIGIN, resolve_virtual_request};
use crate::window_mgmt::{
    DisplayWorkArea, RectPx, WindowCommand, WindowController, WindowLayoutPlanner,
    WindowSplitRatio, parse_window_query,
};
use anyhow::{Context, Result};
use serde::Serialize;
use std::collections::HashSet;
use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

const RELEASES_PAGE_URL: &str = "https://github.com/Surfire/Lumen/releases";

fn cached_hardware_capability() -> &'static HardwareCapability {
    static HW: OnceLock<HardwareCapability> = OnceLock::new();
    HW.get_or_init(detect_hardware_capability)
}

/// Runs the interactive Windows launcher message loop or `--smoke` self-check.
pub fn run(smoke: bool) -> Result<()> {
    run_with_options(smoke, None)
}

/// Runs the launcher host or `--smoke` self-check with optional CLI parameters.
pub fn run_with_options(smoke: bool, onedrive_sample: Option<PathBuf>) -> Result<()> {
    run_with_launch_options(smoke, onedrive_sample, false)
}

/// Runs the launcher host or `--smoke` self-check with optional CLI parameters and `--background`/`--hidden`.
pub fn run_with_launch_options(
    smoke: bool,
    onedrive_sample: Option<PathBuf>,
    start_hidden: bool,
) -> Result<()> {
    if smoke {
        return run_smoke(onedrive_sample.as_deref());
    }

    #[cfg(windows)]
    {
        windows_host::run_desktop_shell(start_hidden)
    }

    #[cfg(not(windows))]
    {
        let _ = (onedrive_sample, start_hidden);
        anyhow::bail!("lumen-win desktop shell is only supported on Windows")
    }
}

/// Returns `true` for desktop/taskbar/tray/popup-menu window classes that must never
/// replace the tracked external target application window.
#[cfg(any(windows, test))]
pub(crate) fn is_ignored_shell_window_class(class_name: &str) -> bool {
    matches!(
        class_name,
        "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "NotifyIconOverflowWindow"
            | "TopLevelWindowForOverflowXamlIsland"
            | "TaskListThumbnailWnd"
            | "Progman"
            | "WorkerW"
            | "#32768"
            | "MultitaskingViewFrame"
            | "Windows.UI.Core.CoreWindow"
    )
}

/// Hydration lifecycle notification posted back from a background worker to `HostCore`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewHydrationMsg {
    pub generation: u64,
    pub path: String,
    pub name: String,
    pub provider: String,
    pub floating: bool,
    pub event: HydrationEvent,
}

/// Asynchronous preview render result posted from the preview worker back to `HostCore`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewRenderResultMsg {
    pub generation: u64,
    pub path: String,
    pub floating: bool,
    pub allow_cloud_download: bool,
    pub outcome: PreviewOutcome,
}

/// Asynchronous Lane 2 search / icon-hydration event posted back to `HostCore`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchWorkerEvent {
    IconsPatched {
        generation: u64,
        icons: Vec<(String, String)>,
    },
    ResultsReady {
        generation: u64,
        rows: Vec<ResultRow>,
    },
}

/// Side-effect commands produced by pure `HostCore` state transitions for the native shell.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug)]
pub enum HostEffect {
    SendToUi(HostToUi),
    SendToSettings(HostToUi),
    PushSelectionUpdate(usize),
    ResizePanel,
    HidePanel,
    ShowFloatingPreview(PreviewUiState),
    HideFloatingPreview,
    RebindHotKey(HotKeyConfig),
    SyncQuickLookHook(bool),
    PerformShellAction {
        action_id: String,
        path: String,
    },
    EmptyRecycleBin,
    OpenSettingsWindow(Option<String>),
    OpenAgentWindow {
        select_session_id: Option<String>,
        initial_prompt: Option<String>,
    },
    SendToAgent(HostToUi),
    StartAgentWorkspaceRun {
        session_id: Option<String>,
        prompt: String,
        workspace_dir: Option<String>,
        active_skill: Option<String>,
    },
    PickAgentWorkspaceFolder,
    LaunchAgentTerminal {
        command: String,
        cwd: Option<String>,
    },
    RefreshSettingsProbes,
    UpdateTheme(bool),
    UpdateLocale(bool),
    ScheduleAsyncSearch {
        generation: u64,
        state: QueryState,
        lane1_rows: Vec<ResultRow>,
        settings: WinSettings,
        captured_context: Option<CapturedContext>,
        locale: String,
        frecency: FrecencyStore,
        now_ms: u64,
    },
    StartPreviewRender {
        generation: u64,
        path: String,
        query: Option<String>,
        sheet_index: usize,
        page: usize,
        locale: String,
        floating: bool,
        allow_cloud_download: bool,
        debounce_ms: u64,
    },
    StartPreviewHydration {
        generation: u64,
        path: String,
        name: String,
        provider: String,
        floating: bool,
        cancel: Arc<AtomicBool>,
    },
    ExecuteWindowCommand {
        cmd_id: String,
        target_hwnd: isize,
    },
    StartAiPrompt {
        generation: u64,
        mode: String,
        text: String,
        target_lang: String,
        grounded_context: Option<String>,
        citations: Vec<RagCitationView>,
        rag_notice: Option<String>,
        provider: TranslationProviderView,
        api_key: Option<String>,
        can_replace: bool,
        cancel: Arc<AtomicBool>,
    },
    FetchAiModels {
        base_url: String,
        api_key: Option<String>,
    },
    TestAiProvider {
        provider_name: String,
        base_url: String,
        model: String,
        api_key: Option<String>,
    },
    RefreshCurrencyRates,
    RefreshBookmarks,
    RunScript {
        entry: ScriptEntry,
        argument: Option<String>,
        selected_paths: Vec<String>,
    },
    PasteText {
        text: String,
        target_hwnd: isize,
    },
    PasteClipboardItem {
        item: ClipboardHistoryItem,
        target_hwnd: isize,
    },
    CopyText {
        text: String,
        toast_message: Option<String>,
    },
    CopyClipboardItem {
        item: ClipboardHistoryItem,
        toast_message: Option<String>,
    },
    ReplaceForegroundSelection {
        target_hwnd: isize,
        text: String,
    },
    PickFolderFor(String),
    PickFileForDiagnosis,
    PickMigrationImport,
    PickMigrationExport,
    TriggerReindex,
    ApplyIndexScope(IndexScopeView),
    RequestContentScopePreview(IndexScopeView),
    IndexExternalVolume(PathBuf),
    OpenDataDir(PathBuf),
    OpenUrl(String),
    StartGemmaDownload {
        include_projector: bool,
        mirror: String,
        cancel: Arc<AtomicBool>,
    },
    TriggerGemmaIndex,
    WarmGemmaSession,
    OpenGemmaDir(PathBuf),
    TestLocalOpenAiEmbedding {
        url: String,
        model: String,
    },
    PickOfflineGemmaFile,
    ImportOfflineGemmaFile {
        src_path: PathBuf,
        gemma_home: PathBuf,
    },
    CheckForUpdates,
    DownloadVerifiedUpdate {
        manifest: WindowsReleaseManifest,
        dest_dir: PathBuf,
        cancel: Arc<AtomicBool>,
    },
    LaunchVerifiedUpdate {
        path: PathBuf,
        expected_sha256: String,
    },
    ExecuteQuickSwitch {
        dialog: DialogContext,
        path: PathBuf,
        is_dir: bool,
    },
    StartPanelDrag,
    ResetPanelPosition,
    StartFileDrag {
        path: PathBuf,
    },
}

#[cfg_attr(not(windows), allow(dead_code))]
#[cfg(test)]
fn settings_window_title(is_zh: bool) -> &'static str {
    if is_zh {
        "Lumen 偏好设置"
    } else {
        "Lumen Settings"
    }
}

#[cfg(windows)]
fn settings_window_title_for_locale(locale: &str) -> &'static str {
    crate::i18n::pick(locale, "Lumen 偏好设置", "Lumen Settings")
}

/// Win32 file dialog filter for importing offline Gemma assets (`.gguf` weights or runtime `.zip`).
pub const OFFLINE_GEMMA_FILE_FILTER: &str =
    "Gemma Assets (*.gguf;*.zip)\0*.gguf;*.zip\0All Files (*.*)\0*.*\0\0";

/// Narrow adapter for selecting a local Gemma model, projector, or runtime archive.
pub trait OfflineGemmaDialogAdapter {
    fn pick_offline_gemma_file(&self) -> Option<PathBuf>;
}

#[cfg(any(windows, test))]
fn parse_win32_filter_specs(filter: &str) -> Vec<(String, String)> {
    let parts: Vec<&str> = filter.split('\0').filter(|s| !s.is_empty()).collect();
    parts
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| (pair[0].to_string(), pair[1].to_string()))
        .collect()
}

/// Default no-op `DialogAdapter` used until Wave 2 integrates `Win32DialogAdapter`.
#[derive(Debug, Default)]
pub struct NoopDialogAdapter;

impl DialogAdapter for NoopDialogAdapter {
    fn active_dialog(&self) -> Option<DialogContext> {
        None
    }

    fn switch_folder(&self, _dialog: &DialogContext, _folder: &Path) -> Result<SwitchOutcome> {
        Ok(SwitchOutcome::NoActiveDialog)
    }

    fn select_file(&self, _dialog: &DialogContext, _file: &Path) -> Result<SwitchOutcome> {
        Ok(SwitchOutcome::NoActiveDialog)
    }
}

/// Pure, cross-platform state controller behind the Win32 + WebView2 launcher host.
pub struct HostCore {
    engine: EngineHandle,
    apps: Arc<AppCatalog>,
    settings: WinSettings,
    settings_path: PathBuf,
    data_dir: PathBuf,
    dialog_adapter: Box<dyn DialogAdapter>,
    preview_registry: Arc<Mutex<PreviewResourceRegistry>>,
    file_icons: Arc<FileIconCache>,
    frecency: FrecencyStore,
    currency_store: CurrencyRateStore,
    snippets: SnippetLibrary,
    clipboard: ClipboardHistoryStore,
    clipboard_tracker: Arc<Mutex<ClipboardTracker>>,
    bookmarks: BookmarkLibrary,
    scripts: ScriptCatalog,
    secrets: SecretStore,
    captured_context: Option<CapturedContext>,
    last_foreground_hwnd: isize,
    file_diagnosis: Option<FileDiagnosisView>,
    content_scope_preview: Option<ContentScopePreviewView>,
    cached_external_volumes: Option<Vec<ExternalVolumeView>>,
    pending_snippet_prefill: Option<String>,
    query: String,
    scope_stack: Vec<ScopeBreadcrumb>,
    mode: Option<String>,
    results: Vec<ResultRow>,
    selected_index: usize,
    overlay: OverlayState,
    context_items: Vec<ContextActionItem>,
    preview_state: PreviewUiState,
    preview_sheet_index: usize,
    preview_pdf_page: usize,
    floating_preview_open: bool,
    floating_preview_state: PreviewUiState,
    floating_preview_from_explorer: bool,
    ai_card_open: bool,
    script_card_open: bool,
    ime_composing: bool,
    hotkey_status: HotKeyStatus,
    system_dark_mode: bool,
    system_locale: String,
    locale: String,
    active_dialog: Option<DialogContext>,
    quick_switch_folders: Vec<QuickSwitchFolder>,
    search_gen: Arc<AtomicU64>,
    preview_render_gen: Arc<AtomicU64>,
    preview_hydration_gen: u64,
    preview_hydration_cancel: Arc<AtomicBool>,
    ai_request_gen: u64,
    ai_cancel: Arc<AtomicBool>,
    cached_mft_volumes: Vec<NtfsVolumeInfo>,
    cached_ocr_languages: Vec<String>,
    cached_gemma_home: Option<GemmaHomeStatus>,
    cached_gemma_counts: (u64, u64),
    gemma_downloading: bool,
    gemma_indexing: bool,
    gemma_progress_pct: Option<u8>,
    gemma_status_msg: Option<String>,
    gemma_cancel: Arc<AtomicBool>,
    local_openai_test_result: Option<String>,
    #[cfg(test)]
    gemma_home_override: Option<PathBuf>,
    update_status: UpdateStatusView,
    update_manifest: Option<WindowsReleaseManifest>,
    update_cancel: Arc<AtomicBool>,
    last_update_check_at: Option<u64>,
    settings_window_visible: bool,
    backdrop_active: bool,
    settings_backdrop_active: bool,
    agent_runtime: Option<Arc<lumen::agent::AgentRuntime>>,
    last_transient_qa: Option<lumen::agent::types::TransientTurnSnapshot>,
    pending_agent_session_id: Option<String>,
}

impl HostCore {
    pub fn new(
        engine: EngineHandle,
        apps: AppCatalog,
        settings: WinSettings,
        settings_path: PathBuf,
        dialog_adapter: Box<dyn DialogAdapter>,
        dark_mode: bool,
        locale: String,
    ) -> Self {
        Self::new_with_options(
            engine,
            apps,
            settings,
            settings_path,
            dialog_adapter,
            dark_mode,
            locale,
            false,
        )
    }

    /// Creates `HostCore` without blocking on `ScriptCatalog::scan` at startup; scripts, apps,
    /// and bookmarks are loaded asynchronously by the background startup discovery worker.
    pub fn new_deferred_discovery(
        engine: EngineHandle,
        settings: WinSettings,
        settings_path: PathBuf,
        dialog_adapter: Box<dyn DialogAdapter>,
        dark_mode: bool,
        locale: String,
    ) -> Self {
        Self::new_with_options(
            engine,
            AppCatalog::default(),
            settings,
            settings_path,
            dialog_adapter,
            dark_mode,
            locale,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn new_with_options(
        engine: EngineHandle,
        apps: AppCatalog,
        settings: WinSettings,
        settings_path: PathBuf,
        dialog_adapter: Box<dyn DialogAdapter>,
        dark_mode: bool,
        locale: String,
        defer_discovery: bool,
    ) -> Self {
        let mut normalized_settings = settings;
        normalized_settings.normalize();

        let data_dir = settings_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(crate::paths::lumen_data_dir);
        let is_default_dir = settings_path == WinSettings::default_path();

        let frecency = FrecencyStore::load(data_dir.join("frecency.json"));
        let currency_store = CurrencyRateStore::load(
            data_dir.join("currency-rates.json"),
            normalized_settings.currency_auto_refresh,
        );
        let snippets_path = data_dir.join("Snippets").join("snippets.json");
        let snippets = SnippetLibrary::load(&snippets_path).unwrap_or_else(|_| {
            SnippetLibrary::load(data_dir.join("Snippets").join("snippets.recovery.json"))
                .expect("fresh snippet library")
        });
        let clipboard_path = data_dir.join("clipboard-history.json");
        let clipboard =
            ClipboardHistoryStore::load(&clipboard_path, normalized_settings.clipboard_limit)
                .unwrap_or_else(|_| {
                    ClipboardHistoryStore::load(
                        data_dir.join("clipboard-history.recovery.json"),
                        normalized_settings.clipboard_limit,
                    )
                    .expect("fresh clipboard store")
                });
        let secrets_path = data_dir.join("secrets.json");
        let secrets = SecretStore::load(&secrets_path).unwrap_or_else(|_| {
            SecretStore::load(data_dir.join("secrets.recovery.json")).expect("fresh secret store")
        });
        let bookmarks = BookmarkLibrary::new(normalized_settings.bookmarks_enabled);
        let scripts = if !defer_discovery
            && normalized_settings.scripts_enabled
            && (is_default_dir || normalized_settings.scripts_folder.is_some())
        {
            ScriptCatalog::scan(normalized_settings.scripts_folder.as_deref())
        } else {
            ScriptCatalog::default()
        };

        let hotkey_status = HotKeyStatus {
            active: false,
            shortcut: normalized_settings.hotkey.format_shortcut(),
            conflict: None,
        };
        let resolved_locale = normalized_settings
            .locale
            .clone()
            .unwrap_or_else(|| locale.clone());

        let mut core = Self {
            engine,
            apps: Arc::new(apps),
            settings: normalized_settings,
            settings_path,
            data_dir,
            dialog_adapter,
            preview_registry: Arc::new(Mutex::new(PreviewResourceRegistry::new())),
            file_icons: Arc::new(FileIconCache::new()),
            frecency,
            currency_store,
            snippets,
            clipboard,
            clipboard_tracker: Arc::new(Mutex::new(ClipboardTracker::new(initial_clipboard_seq()))),
            bookmarks,
            scripts,
            secrets,
            captured_context: None,
            last_foreground_hwnd: 0,
            file_diagnosis: None,
            content_scope_preview: None,
            cached_external_volumes: None,
            pending_snippet_prefill: None,
            query: String::new(),
            scope_stack: Vec::new(),
            mode: None,
            results: Vec::new(),
            selected_index: 0,
            overlay: OverlayState::None,
            context_items: Vec::new(),
            preview_state: PreviewUiState::Hidden,
            preview_sheet_index: 0,
            preview_pdf_page: 0,
            floating_preview_open: false,
            floating_preview_state: PreviewUiState::Hidden,
            floating_preview_from_explorer: false,
            ai_card_open: false,
            script_card_open: false,
            ime_composing: false,
            hotkey_status,
            system_dark_mode: dark_mode,
            system_locale: locale,
            locale: resolved_locale,
            active_dialog: None,
            quick_switch_folders: Vec::new(),
            search_gen: Arc::new(AtomicU64::new(0)),
            preview_render_gen: Arc::new(AtomicU64::new(0)),
            preview_hydration_gen: 0,
            preview_hydration_cancel: Arc::new(AtomicBool::new(false)),
            ai_request_gen: 0,
            ai_cancel: Arc::new(AtomicBool::new(false)),
            cached_mft_volumes: Vec::new(),
            cached_ocr_languages: Vec::new(),
            cached_gemma_home: None,
            cached_gemma_counts: (0, 0),
            gemma_downloading: false,
            gemma_indexing: false,
            gemma_progress_pct: None,
            gemma_status_msg: None,
            gemma_cancel: Arc::new(AtomicBool::new(false)),
            local_openai_test_result: None,
            #[cfg(test)]
            gemma_home_override: None,
            update_status: UpdateStatusView {
                state: "idle".to_string(),
                ..UpdateStatusView::default()
            },
            update_manifest: None,
            update_cancel: Arc::new(AtomicBool::new(false)),
            last_update_check_at: None,
            settings_window_visible: true,
            backdrop_active: false,
            settings_backdrop_active: false,
            agent_runtime: None,
            last_transient_qa: None,
            pending_agent_session_id: None,
        };
        core.sync_engine_embedding_config();
        core.refresh_results();
        core
    }

    pub fn search_gen_handle(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.search_gen)
    }

    pub fn preview_render_gen_handle(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.preview_render_gen)
    }

    pub fn apps_handle(&self) -> Arc<AppCatalog> {
        Arc::clone(&self.apps)
    }

    pub fn file_icons_handle(&self) -> Arc<FileIconCache> {
        Arc::clone(&self.file_icons)
    }

    pub fn preview_registry(&self) -> Arc<Mutex<PreviewResourceRegistry>> {
        Arc::clone(&self.preview_registry)
    }

    pub fn engine(&self) -> &EngineHandle {
        &self.engine
    }

    pub fn settings(&self) -> &WinSettings {
        &self.settings
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn clipboard_tracker_handle(&self) -> Arc<Mutex<ClipboardTracker>> {
        Arc::clone(&self.clipboard_tracker)
    }

    pub fn hotkey_config(&self) -> HotKeyConfig {
        self.settings.hotkey
    }

    pub fn set_hotkey_status(&mut self, status: HotKeyStatus) {
        self.hotkey_status = status;
    }

    pub fn set_settings_window_visible(&mut self, visible: bool) {
        self.settings_window_visible = visible;
        self.engine.set_settings_visible(visible);
    }

    pub fn set_backdrop_active(&mut self, active: bool) {
        self.backdrop_active = active;
    }

    pub fn set_settings_backdrop_active(&mut self, active: bool) {
        self.settings_backdrop_active = active;
    }

    pub fn saved_panel_position(&self, monitor_key: &str) -> Option<(i32, i32)> {
        self.settings
            .saved_panel_positions
            .get(monitor_key)
            .map(|p| (p.x, p.y))
    }

    pub fn save_panel_position(&mut self, monitor_key: &str, x: i32, y: i32) -> Vec<HostEffect> {
        if monitor_key.trim().is_empty() {
            return Vec::new();
        }
        self.settings
            .saved_panel_positions
            .insert(monitor_key.to_string(), SavedPanelPosition { x, y });
        self.persist_settings()
    }

    pub fn clear_panel_position(&mut self, monitor_key: &str) -> Vec<HostEffect> {
        if self
            .settings
            .saved_panel_positions
            .remove(monitor_key)
            .is_some()
        {
            self.persist_settings()
        } else {
            Vec::new()
        }
    }

    pub fn handle_hotkey_rebind_failed(
        &mut self,
        previous: HotKeyConfig,
        status: HotKeyStatus,
        conflict_toast: String,
    ) -> Vec<HostEffect> {
        self.settings.hotkey = previous;
        self.hotkey_status = status;
        let mut effects = self.persist_settings();
        effects.push(toast_error(conflict_toast));
        effects.push(self.state_update_effect());
        self.push_settings_snapshot_into(&mut effects);
        effects
    }

    pub fn effective_dark_mode(&self) -> bool {
        match self
            .settings
            .theme_mode
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "dark" => true,
            "light" => false,
            _ => self.system_dark_mode,
        }
    }

    pub fn set_dark_mode(&mut self, dark_mode: bool) {
        self.system_dark_mode = dark_mode;
    }

    pub fn locale(&self) -> &str {
        &self.locale
    }

    pub fn is_zh(&self) -> bool {
        crate::i18n::AppLocale::from_locale_str(&self.locale) == crate::i18n::AppLocale::ZhHans
    }

    pub fn set_ime_composing(&mut self, active: bool) {
        self.ime_composing = active;
    }

    pub fn ime_composing(&self) -> bool {
        self.ime_composing
    }

    pub fn floating_preview_open(&self) -> bool {
        self.floating_preview_open
    }

    pub fn set_floating_preview_open(&mut self, open: bool) {
        self.floating_preview_open = open;
    }

    pub fn floating_preview_from_explorer(&self) -> bool {
        self.floating_preview_from_explorer
    }

    pub fn set_floating_preview_from_explorer(&mut self, from_explorer: bool) {
        self.floating_preview_from_explorer = from_explorer;
    }

    pub fn set_floating_preview_state(&mut self, state: PreviewUiState) {
        self.floating_preview_state = state;
    }

    pub fn update_status(&self) -> &UpdateStatusView {
        &self.update_status
    }

    /// Opens the floating QuickLook window for an Explorer/Desktop selected item (`from_explorer = true`)
    /// with explicit cloud download permission (`allow_cloud_download = true`).
    pub fn open_explorer_quicklook_preview(&mut self, path: String) -> Vec<HostEffect> {
        self.preview_sheet_index = 0;
        self.preview_pdf_page = 0;
        self.open_floating_preview_with_options(path, true, true)
    }

    fn floating_preview_update_effect(&self) -> HostEffect {
        HostEffect::SendToUi(HostToUi::FloatingPreviewUpdate {
            state: self.floating_preview_state.clone(),
            dark_mode: self.effective_dark_mode(),
            locale: self.locale.clone(),
            from_explorer: self.floating_preview_from_explorer,
        })
    }

    fn floating_preview_path(&self) -> Option<String> {
        match &self.floating_preview_state {
            PreviewUiState::Loading { path }
            | PreviewUiState::Placeholder { path, .. }
            | PreviewUiState::Downloading { path, .. }
            | PreviewUiState::Unavailable { path, .. } => Some(path.clone()),
            PreviewUiState::Ready(payload) => Some(payload.path.clone()),
            PreviewUiState::Hidden => None,
        }
    }

    pub fn ai_request_gen(&self) -> u64 {
        self.ai_request_gen
    }

    pub fn set_script_card_open(&mut self, open: bool) {
        self.script_card_open = open;
        if open {
            self.ai_card_open = false;
        }
    }

    pub fn refresh_apps(&mut self, apps: AppCatalog) {
        self.apps = Arc::new(apps);
        self.refresh_results();
    }

    pub fn update_scripts_catalog(&mut self, scripts: ScriptCatalog) {
        if self.settings.scripts_enabled {
            self.scripts = scripts;
            self.refresh_results();
        }
    }

    fn t<'a>(&self, zh: &'a str, en: &'a str) -> &'a str {
        crate::i18n::pick(&self.locale, zh, en)
    }

    fn next_search_gen(&self) -> u64 {
        self.search_gen.fetch_add(1, Ordering::AcqRel) + 1
    }

    fn next_preview_render_gen(&self) -> u64 {
        self.preview_render_gen.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub fn cancel_preview_render(&self) {
        self.preview_render_gen.fetch_add(1, Ordering::AcqRel);
    }

    pub fn read_fresh_clipboard_text(
        &self,
        read_text: impl FnOnce() -> Option<String>,
    ) -> Option<String> {
        let tracker = self.clipboard_tracker.lock().ok()?;
        tracker.fresh_text(self.settings.clipboard_enabled, Instant::now(), read_text)
    }

    pub fn record_system_clipboard_change(
        &mut self,
        seq: u32,
        sensitive: bool,
        text: Option<String>,
        source_app: Option<String>,
    ) {
        if let Ok(mut tracker) = self.clipboard_tracker.lock() {
            tracker.record_system_change(seq, sensitive, Instant::now());
        }
        if self.settings.clipboard_enabled
            && !sensitive
            && let Some(raw) = text
            && !raw.trim().is_empty()
        {
            let now_ms = current_unix_ms();
            if self
                .clipboard
                .record_text_with_source(&raw, now_ms, source_app)
                .is_some()
            {
                let _ = self.clipboard.save();
            }
        }
    }

    pub fn record_system_clipboard_image(
        &mut self,
        seq: u32,
        sensitive: bool,
        png_bytes: Vec<u8>,
        thumbnail_data_uri: Option<String>,
        source_app: Option<String>,
    ) {
        if let Ok(mut tracker) = self.clipboard_tracker.lock() {
            tracker.record_system_change(seq, sensitive, Instant::now());
        }
        if self.settings.clipboard_enabled && !sensitive && !png_bytes.is_empty() {
            let now_ms = current_unix_ms();
            if self
                .clipboard
                .record_image(&png_bytes, thumbnail_data_uri, source_app, now_ms)
                .is_some()
            {
                let _ = self.clipboard.save();
            }
        }
    }

    pub fn record_system_clipboard_files(
        &mut self,
        seq: u32,
        sensitive: bool,
        paths: Vec<String>,
        source_app: Option<String>,
    ) {
        if let Ok(mut tracker) = self.clipboard_tracker.lock() {
            tracker.record_system_change(seq, sensitive, Instant::now());
        }
        if self.settings.clipboard_enabled && !sensitive && !paths.is_empty() {
            let now_ms = current_unix_ms();
            if self
                .clipboard
                .record_files(paths, source_app, now_ms)
                .is_some()
            {
                let _ = self.clipboard.save();
            }
        }
    }

    pub fn mark_clipboard_self_write(&mut self, seq: u32, consume: bool) {
        if let Ok(mut tracker) = self.clipboard_tracker.lock() {
            tracker.mark_self_write(seq);
            if consume {
                tracker.mark_consumed_or_stripped();
            }
        }
    }

    pub fn mark_clipboard_consumed_or_stripped(&mut self) {
        if let Ok(mut tracker) = self.clipboard_tracker.lock() {
            tracker.mark_consumed_or_stripped();
        }
    }

    pub fn cancel_preview_hydration(&mut self) {
        self.preview_hydration_cancel.store(true, Ordering::Release);
        self.preview_hydration_gen = self.preview_hydration_gen.wrapping_add(1);
    }

    pub fn cancel_ai_prompt(&mut self) {
        self.ai_cancel.store(true, Ordering::Release);
        self.ai_request_gen = self.ai_request_gen.wrapping_add(1);
    }

    pub fn update_currency_snapshot(&mut self, store: CurrencyRateStore) {
        self.currency_store = store;
        self.refresh_results();
    }

    pub fn currency_cache_path(&self) -> PathBuf {
        self.currency_store.cache_path().to_path_buf()
    }

    pub fn currency_needs_auto_refresh(&self) -> bool {
        self.settings.currency_auto_refresh && self.currency_store.is_stale()
    }

    pub fn update_bookmarks_library(&mut self, bookmarks: BookmarkLibrary) {
        if self.settings.bookmarks_enabled {
            self.bookmarks = bookmarks;
            self.refresh_results();
        }
    }

    fn sync_engine_embedding_config(&self) {
        self.engine.set_embedding_config(EmbeddingRuntimeConfig {
            enabled: self.settings.gemma_semantic_enabled,
            backend: self.settings.embedding_backend.clone(),
            local_openai_url: self.settings.local_openai_url.clone(),
            local_openai_model: self.settings.local_openai_model.clone(),
        });
    }

    pub fn update_file_diagnosis(&mut self, path: &Path) {
        self.file_diagnosis = Some(self.engine.diagnose_file(path));
    }

    pub fn set_file_diagnosis(&mut self, diagnosis: FileDiagnosisView) {
        self.file_diagnosis = Some(diagnosis);
    }

    pub fn set_external_volumes(&mut self, volumes: Vec<ExternalVolumeView>) {
        self.cached_external_volumes = Some(volumes);
    }

    pub fn handle_content_scope_preview_ready(
        &mut self,
        result: Result<ContentScopePreviewView, String>,
    ) -> Vec<HostEffect> {
        let mut effects = Vec::new();
        match result {
            Ok(preview) => {
                self.content_scope_preview = Some(preview);
                self.push_settings_snapshot_into(&mut effects);
            }
            Err(err) => {
                self.content_scope_preview = None;
                self.push_settings_snapshot_into(&mut effects);
                effects.push(toast_error(err));
            }
        }
        effects
    }

    pub fn handle_script_output(
        &mut self,
        mode: ScriptMode,
        output: ScriptOutputView,
    ) -> Vec<HostEffect> {
        let first_line = |raw: &str| -> Option<String> {
            raw.lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .map(str::to_string)
        };
        match mode {
            ScriptMode::Silent => {
                self.script_card_open = false;
                let mut effects = Vec::new();
                if output.exit_code != 0 {
                    let detail = first_line(&output.stderr)
                        .or_else(|| first_line(&output.stdout))
                        .unwrap_or_else(|| format!("exit {}", output.exit_code));
                    effects.push(toast_error(if self.is_zh() {
                        format!("脚本「{}」执行失败：{detail}", output.title)
                    } else {
                        format!("Script '{}' failed: {detail}", output.title)
                    }));
                } else {
                    let summary = first_line(&output.stdout).unwrap_or_else(|| {
                        if self.is_zh() {
                            format!("已执行「{}」", output.title)
                        } else {
                            format!("Completed '{}'", output.title)
                        }
                    });
                    effects.push(toast_info(summary));
                }
                effects.push(HostEffect::ResizePanel);
                effects
            }
            ScriptMode::Compact if output.exit_code == 0 => {
                self.script_card_open = false;
                let summary = first_line(&output.stdout).unwrap_or_else(|| {
                    if self.is_zh() {
                        format!("已执行「{}」", output.title)
                    } else {
                        format!("Completed '{}'", output.title)
                    }
                });
                vec![toast_info(summary), HostEffect::ResizePanel]
            }
            ScriptMode::Compact | ScriptMode::FullOutput | ScriptMode::Inline => {
                self.script_card_open = true;
                self.ai_card_open = false;
                vec![
                    HostEffect::SendToUi(HostToUi::ScriptOutput(output)),
                    HostEffect::ResizePanel,
                ]
            }
        }
    }

    /// Probes active native Open/Save dialog before showing the launcher panel.
    pub fn prepare_for_show(&mut self) -> Vec<HostEffect> {
        self.prepare_for_show_with_context(0, None)
    }

    /// Captures foreground dialog, selection/clipboard context, and prepares the panel to show.
    pub fn prepare_for_show_with_context(
        &mut self,
        foreground_hwnd: isize,
        captured_context: Option<CapturedContext>,
    ) -> Vec<HostEffect> {
        self.last_foreground_hwnd = foreground_hwnd;
        self.captured_context = captured_context;
        self.ai_card_open = false;
        self.script_card_open = false;

        self.active_dialog = self.dialog_adapter.active_dialog_for_hwnd(foreground_hwnd);
        self.quick_switch_folders = if self.active_dialog.is_some() {
            let explorer = {
                let adapter_folders = self.dialog_adapter.open_explorer_folders();
                if adapter_folders.is_empty() {
                    open_explorer_folders()
                } else {
                    adapter_folders
                }
            };
            merge_quick_switch_folders(&self.settings.quick_switch_folders, explorer)
        } else {
            Vec::new()
        };
        self.refresh_results();
        vec![self.state_update_effect(), HostEffect::ResizePanel]
    }

    /// Computes logical `(width, height)` for the current launcher panel state.
    pub fn is_clipboard_panel_mode(&self) -> bool {
        self.active_dialog.is_none()
            && (self.mode.as_deref() == Some("clipboard")
                || (self.scope_stack.is_empty() && clipboard_command_tail(&self.query).is_some()))
    }

    pub fn current_logical_size(&self) -> (i32, i32) {
        let has_banner = self.file_dialog_banner().is_some();
        let empty_query = self.query.trim().is_empty() && self.scope_stack.is_empty();
        let (mut w, mut h) =
            PanelGeometry::compute_size(&self.results, &self.overlay, has_banner, empty_query);
        let shell_chrome = PanelGeometry::HEADER_HEIGHT
            + PanelGeometry::FOOTER_HEIGHT
            + if has_banner {
                PanelGeometry::BANNER_HEIGHT
            } else {
                0
            };
        if self.captured_context.is_some() {
            h += 32;
        }
        let showing_filter_hints = !empty_query
            && !self.ai_card_open
            && !self.script_card_open
            && !self.is_clipboard_panel_mode()
            && crate::search::has_query_filter_hints(&self.query);
        if showing_filter_hints {
            h += 32;
        }
        let showing_pinned_snippets = empty_query
            && self.active_dialog.is_none()
            && !self.ai_card_open
            && !self.script_card_open
            && !self.snippets.pinned_views().is_empty();
        if showing_pinned_snippets {
            h += 36;
        }
        if self.is_clipboard_panel_mode()
            && !self.results.is_empty()
            && matches!(self.overlay, OverlayState::None)
        {
            w = w.max(760);
            let cb_min_h = shell_chrome
                + if self.captured_context.is_some() {
                    32
                } else {
                    0
                }
                + 340;
            h = h.max(cb_min_h);
        }
        if self.ai_card_open || self.script_card_open {
            let card_min_h = PanelGeometry::HEADER_HEIGHT
                + PanelGeometry::FOOTER_HEIGHT
                + if has_banner {
                    PanelGeometry::BANNER_HEIGHT
                } else {
                    0
                }
                + if self.captured_context.is_some() {
                    32
                } else {
                    0
                }
                + 300;
            h = h.max(card_min_h);
        }
        (w, h)
    }

    fn enrich_clipboard_view_image_url(
        &self,
        view: &mut crate::protocol::ClipboardItemView,
    ) -> bool {
        let safe_id: String = view
            .id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if safe_id.is_empty() {
            return false;
        }
        let token = format!("res/cb-{safe_id}");
        let url = format!("{PREVIEW_ORIGIN}/{token}");

        if let Ok(reg) = self.preview_registry.lock()
            && reg.get(&token).is_some()
        {
            view.image_data_uri = Some(url);
            return true;
        }

        let (path_candidate, mime) = if view.kind == "image" {
            let Some(fp) = view.file_path.as_deref() else {
                return false;
            };
            (PathBuf::from(fp), "image/png")
        } else if view.kind == "files" && view.paths.len() == 1 {
            let p = PathBuf::from(&view.paths[0]);
            let Some(mime) = clipboard_image_mime_for_path(&p) else {
                return false;
            };
            (p, mime)
        } else {
            return false;
        };

        if is_path_cloud_placeholder_or_disallowed(&path_candidate) {
            return false;
        }
        let Ok(meta) = fs::symlink_metadata(&path_candidate) else {
            return false;
        };
        if meta.file_type().is_symlink()
            || !meta.is_file()
            || meta.len() == 0
            || meta.len() > MAX_IMAGE_PNG_BYTES as u64
        {
            return false;
        }
        let Ok(bytes) = fs::read(&path_candidate) else {
            return false;
        };
        if bytes.is_empty() || bytes.len() > MAX_IMAGE_PNG_BYTES {
            return false;
        }
        if let Ok(mut reg) = self.preview_registry.lock() {
            reg.insert(token, mime.to_string(), bytes);
            view.image_data_uri = Some(url);
            true
        } else {
            false
        }
    }

    pub fn state_update_message(&self) -> HostToUi {
        let clipboard_tail = if self.active_dialog.is_none() {
            if self.mode.as_deref() == Some("clipboard") {
                Some(self.query.trim())
            } else if self.scope_stack.is_empty() {
                clipboard_command_tail(&self.query)
            } else {
                None
            }
        } else {
            None
        };
        let panel_mode = if self.active_dialog.is_some() {
            "quick_switch"
        } else if clipboard_tail.is_some() {
            "clipboard"
        } else {
            "search"
        };
        let mut clipboard_items = if panel_mode == "clipboard" && self.settings.clipboard_enabled {
            self.clipboard
                .search(clipboard_tail.unwrap_or(""), self.settings.clipboard_limit)
        } else {
            Vec::new()
        };
        if !clipboard_items.is_empty() {
            let len = clipboard_items.len();
            let selected = self.selected_index.min(len.saturating_sub(1));
            for (idx, item) in clipboard_items.iter_mut().enumerate() {
                let near_head = idx < 12;
                let near_sel = idx.abs_diff(selected) <= 4;
                if (near_head || near_sel) && matches!(item.kind.as_str(), "image" | "files") {
                    self.enrich_clipboard_view_image_url(item);
                }
            }
        }
        let is_zh = self.is_zh();
        HostToUi::StateUpdate {
            query: self.query.clone(),
            scope_stack: self.scope_stack.clone(),
            results: self.results.clone(),
            selected_index: self.selected_index,
            panel_mode: panel_mode.to_string(),
            overlay: self.overlay.clone(),
            file_dialog_banner: self.file_dialog_banner(),
            quick_switch_folders: self.quick_switch_folders.clone(),
            hotkey_status: HotKeyStatusView::from(&self.hotkey_status),
            default_file_action: self.settings.default_file_action,
            dark_mode: self.effective_dark_mode(),
            locale: self.locale.clone(),
            index_status: self.engine.cached_status(),
            captured_context: self.captured_context.as_ref().map(|c| c.to_view(is_zh)),
            pinned_snippets: self.snippets.pinned_views(),
            theme_mode: self.settings.theme_mode.clone(),
            clipboard_items,
            backdrop_active: self.backdrop_active,
        }
    }

    fn gemma_home_dir(&self) -> PathBuf {
        #[cfg(test)]
        if let Some(ref override_dir) = self.gemma_home_override {
            return override_dir.clone();
        }
        crate::paths::gemma_home()
    }

    pub fn refresh_gemma_cache(&mut self) {
        self.cached_gemma_home = Some(inspect_gemma_home(&self.gemma_home_dir()));
        self.cached_gemma_counts = self.engine.gemma_coverage_counts();
    }

    pub fn refresh_settings_probes(&mut self) {
        self.cached_mft_volumes = detect_ntfs_volumes();
        self.cached_ocr_languages = lumen::available_ocr_languages();
        self.refresh_gemma_cache();
    }

    pub fn settings_snapshot(&self) -> SettingsSnapshot {
        let active_id = self.settings.active_ai_provider().map(|p| p.id.as_str());
        let ai_providers = self
            .settings
            .ai_providers
            .iter()
            .map(|p| TranslationProviderView {
                id: p.id.clone(),
                name: p.name.clone(),
                base_url: p.base_url.clone(),
                model: p.model.clone(),
                api_format: p.resolved_api_format().to_string(),
                has_api_key: self.secrets.has_secret(&ai_provider_secret_key(&p.id)),
                active: active_id == Some(p.id.as_str()),
            })
            .collect();

        let hw = cached_hardware_capability();
        let gemma_home = self
            .cached_gemma_home
            .clone()
            .unwrap_or_else(|| inspect_gemma_home(&self.gemma_home_dir()));
        let (semantic_chunks, image_vectors) = self.cached_gemma_counts;
        let total_ram_gb = lumen::effective_memory_gib();
        let hardware_advice = crate::gemma_runtime::classify_hardware_advice(
            hw.vulkan_available,
            hw.vram_mb,
            total_ram_gb,
        )
        .to_string();
        let effective_mirror = self.settings.effective_gemma_mirror().to_string();
        let gemma_status = LocalGemmaStatusView {
            vulkan_available: hw.vulkan_available,
            gpu_name: hw.gpu_name.clone(),
            vram_mb: hw.vram_mb,
            avx2_available: hw.avx2_available,
            recommended_backend: hw.recommended_backend.clone(),
            home_dir: gemma_home.home.to_string_lossy().into_owned(),
            has_model: gemma_home.has_model,
            has_projector: gemma_home.has_projector,
            has_runtime: gemma_home.has_runtime,
            semantic_chunks,
            image_vectors,
            downloading: self.gemma_downloading,
            indexing: self.gemma_indexing,
            download_progress_pct: self.gemma_progress_pct,
            status_message: self.gemma_status_msg.clone(),
            hardware_advice,
            total_ram_gb,
            effective_mirror,
        };
        let ocr_status = ImageOcrStatusView {
            available: !self.cached_ocr_languages.is_empty(),
            languages: self.cached_ocr_languages.clone(),
        };
        let mft_status = MftStatusView {
            enabled: self.settings.mft_acceleration_enabled,
            volumes: self
                .cached_mft_volumes
                .iter()
                .map(mft_volume_to_view)
                .collect(),
        };

        SettingsSnapshot {
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            app_build: option_env!("LUMEN_BUILD_NUMBER")
                .unwrap_or("67")
                .to_string(),
            theme_mode: self.settings.theme_mode.clone(),
            dark_mode: self.effective_dark_mode(),
            locale: self.settings.locale.clone(),
            launch_at_login: get_launch_at_login(),
            default_file_action: self.settings.default_file_action,
            hotkey_status: Some(HotKeyStatusView::from(&self.hotkey_status)),
            hotkey_modifiers: self.settings.hotkey.modifiers,
            hotkey_vk: self.settings.hotkey.vk,
            folder_aliases: self
                .settings
                .folder_aliases
                .iter()
                .map(|(k, v)| (k.clone(), v.to_string_lossy().into_owned()))
                .collect(),
            quick_switch_folders: self.settings.quick_switch_folders.clone(),
            clipboard_enabled: self.settings.clipboard_enabled,
            clipboard_limit: self.settings.clipboard_limit,
            clipboard_items: self.clipboard.items.iter().map(|i| i.to_view()).collect(),
            selection_enabled: self.settings.selection_enabled,
            bookmarks_enabled: self.settings.bookmarks_enabled,
            currency_auto_refresh: self.settings.currency_auto_refresh,
            currency_updated_at: self.currency_store.updated_at(),
            explorer_quicklook_enabled: self.settings.explorer_quicklook_enabled,
            show_recent_files: self.settings.show_recent_files,
            snippets: self.snippets.all_views(),
            pending_snippet_prefill: self.pending_snippet_prefill.clone(),
            index_scope: self.engine.cached_scope_view(),
            content_scope_preview: self.content_scope_preview.clone(),
            index_status: Some(self.engine.cached_status()),
            file_diagnosis: self.file_diagnosis.clone(),
            external_volumes: self.cached_external_volumes.clone().unwrap_or_default(),
            ai_providers,
            translation_target_lang: self.settings.translation_target_lang.clone(),
            scripts_enabled: self.settings.scripts_enabled,
            scripts_folder: self
                .settings
                .scripts_folder
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
            scripts: self.scripts.views(),
            data_dir: self.data_dir.to_string_lossy().into_owned(),
            is_portable: crate::paths::is_portable(),
            gemma_status,
            ocr_status,
            mft_status,
            mft_acceleration_enabled: self.settings.mft_acceleration_enabled,
            gemma_semantic_enabled: self.settings.gemma_semantic_enabled,
            embedding_backend: self.settings.embedding_backend.clone(),
            local_openai_url: self.settings.local_openai_url.clone(),
            local_openai_model: self.settings.local_openai_model.clone(),
            gemma_mirror: self.settings.gemma_mirror.clone(),
            local_openai_test_result: self.local_openai_test_result.clone(),
            auto_check_updates: self.settings.auto_check_updates,
            update_channel: self.settings.update_channel,
            update_status: self.update_status.clone(),
            last_update_check_at: self.last_update_check_at,
            custom_quicklinks: self.settings.custom_quicklinks.clone(),
            pinned_apps: self
                .settings
                .pinned_apps
                .iter()
                .map(|app| PinnedAppView {
                    name: app.name.clone(),
                    path: app.path.to_string_lossy().into_owned(),
                })
                .collect(),
            backdrop_active: self.settings_backdrop_active,
        }
    }

    fn state_update_effect(&self) -> HostEffect {
        HostEffect::SendToUi(self.state_update_message())
    }

    fn settings_snapshot_effect(&self) -> HostEffect {
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(Box::new(
            self.settings_snapshot(),
        )))
    }

    fn push_settings_snapshot_into(&self, effects: &mut Vec<HostEffect>) {
        if self.settings_window_visible {
            effects.push(self.settings_snapshot_effect());
        }
    }

    fn file_dialog_banner(&self) -> Option<FileDialogBanner> {
        self.active_dialog.as_ref().map(|dialog| FileDialogBanner {
            app_name: dialog.app_name.clone(),
            kind: match dialog.kind {
                DialogKind::Open => "open".to_string(),
                DialogKind::Save => "save".to_string(),
            },
        })
    }

    /// Dispatches a `UiToHost` message and returns ordered host side-effects.
    pub fn handle_ui_message(&mut self, msg: UiToHost) -> Vec<HostEffect> {
        match msg {
            UiToHost::Ready => {
                self.refresh_results();
                vec![self.state_update_effect(), HostEffect::ResizePanel]
            }
            UiToHost::QueryChanged {
                query,
                scope_stack,
                mode,
            } => self.handle_query_changed(query, scope_stack, mode),
            UiToHost::MoveSelection { delta } => self.handle_move_selection(delta),
            UiToHost::Activate { index, alternate } => self.handle_activate(index, alternate),
            UiToHost::ToggleContextMenu => self.handle_toggle_context_menu(),
            UiToHost::OpenContextMenuAt { index } => self.handle_open_context_menu_at(index),
            UiToHost::RunContextAction { action_id, path } => {
                self.handle_run_context_action(action_id, path)
            }
            UiToHost::RunQuickAction { action_id } => self.handle_run_quick_action(&action_id),
            UiToHost::PushFolderScope { path, name } => self.handle_push_folder_scope(path, name),
            UiToHost::PopFolderScope => self.handle_pop_folder_scope(),
            UiToHost::ToggleInlinePreview => self.handle_toggle_inline_preview(),
            UiToHost::CloseInlinePreview => self.handle_close_inline_preview(),
            UiToHost::OpenFloatingPreview => self.handle_open_floating_preview(),
            UiToHost::CloseFloatingPreview => {
                self.floating_preview_open = false;
                self.floating_preview_state = PreviewUiState::Hidden;
                self.floating_preview_from_explorer = false;
                if !matches!(self.overlay, OverlayState::InlinePreview { .. }) {
                    self.preview_state = PreviewUiState::Hidden;
                }
                vec![HostEffect::HideFloatingPreview]
            }
            UiToHost::FloatingPreviewReady => {
                vec![HostEffect::SendToUi(HostToUi::FloatingPreviewUpdate {
                    state: self.floating_preview_state.clone(),
                    dark_mode: self.effective_dark_mode(),
                    locale: self.locale.clone(),
                    from_explorer: self.floating_preview_from_explorer,
                })]
            }
            UiToHost::ClosePanel => {
                self.dismiss_transient_state();
                vec![
                    HostEffect::HideFloatingPreview,
                    HostEffect::HidePanel,
                    self.state_update_effect(),
                ]
            }
            UiToHost::DismissCard => {
                let was_ai = self.ai_card_open;
                self.cancel_ai_prompt();
                self.ai_card_open = false;
                self.script_card_open = false;
                let mut effects = Vec::new();
                if was_ai {
                    effects.push(HostEffect::SendToUi(HostToUi::AiStreamUpdate(
                        TranslationStateView {
                            status: "idle".to_string(),
                            ..TranslationStateView::default()
                        },
                    )));
                }
                effects.push(HostEffect::ResizePanel);
                effects
            }
            UiToHost::QuickSwitchSelect { path, is_dir } => {
                if let Some(dialog) = self.active_dialog.clone() {
                    self.record_frecency_key(&path);
                    self.execute_quick_switch_target(dialog, &path, is_dir)
                } else {
                    vec![toast_error(
                        self.t("当前没有活动的文件对话框", "No active file dialog"),
                    )]
                }
            }
            UiToHost::QuickSwitchDismiss => {
                self.active_dialog = None;
                self.quick_switch_folders.clear();
                self.refresh_results();
                vec![self.state_update_effect(), HostEffect::ResizePanel]
            }
            UiToHost::SetDefaultFileAction { action } => {
                self.settings.set_default_file_action(action);
                let mut effects = self.persist_settings();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(
                    self.t("已更新默认文件操作", "Updated default file action"),
                ));
                effects
            }
            UiToHost::SetFolderAlias { alias, path } => {
                if !self.settings.set_folder_alias(&alias, PathBuf::from(&path)) {
                    return vec![toast_error(self.t(
                        "文件夹别名不能为空或包含空格",
                        "Folder alias cannot be empty or contain spaces",
                    ))];
                }
                let normalized = alias.trim().trim_start_matches('@').to_ascii_lowercase();
                let mut effects = self.persist_settings();
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(if self.is_zh() {
                    format!("已保存文件夹别名 '{normalized}'")
                } else {
                    format!("Saved folder alias '{normalized}'")
                }));
                effects
            }
            UiToHost::RemoveFolderAlias { alias } => {
                let normalized = alias.trim().trim_start_matches('@').to_ascii_lowercase();
                self.settings.remove_folder_alias(&alias);
                let mut effects = self.persist_settings();
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(if self.is_zh() {
                    format!("已移除文件夹别名 '{normalized}'")
                } else {
                    format!("Removed folder alias '{normalized}'")
                }));
                effects
            }
            UiToHost::SetHotKey { modifiers, vk } => {
                let clean_mods = modifiers & 0x000F;
                let is_function_key = (0x70..=0x87).contains(&vk);
                if vk == 0 || vk > 0xFE || (clean_mods == 0 && !is_function_key) {
                    let msg = if self.is_zh() {
                        "快捷键无效，请搭配 Ctrl / Alt / Shift / Win 或使用功能键"
                    } else {
                        "Invalid shortcut: combine with Ctrl / Alt / Shift / Win or use an F-key"
                    };
                    return vec![toast_error(msg), self.settings_snapshot_effect()];
                }
                self.settings.hotkey = HotKeyConfig {
                    modifiers: clean_mods,
                    vk,
                };
                self.hotkey_status = HotKeyStatus {
                    active: false,
                    shortcut: self.settings.hotkey.format_shortcut(),
                    conflict: None,
                };
                let mut effects = self.persist_settings();
                effects.push(self.settings_snapshot_effect());
                effects.push(HostEffect::RebindHotKey(self.settings.hotkey));
                effects
            }
            UiToHost::ImeComposition { active } => {
                self.ime_composing = active;
                Vec::new()
            }
            UiToHost::PreviewSheetSelect { index } => self.handle_preview_sheet_select(index),
            UiToHost::PreviewPdfPage { page } => self.handle_preview_pdf_page(page),
            UiToHost::OpenCitationPreview {
                path,
                query,
                pdf_page,
            } => self.handle_open_citation_preview(path, query, pdf_page),
            UiToHost::HydrateAndPreview { path, floating } => {
                if floating {
                    self.open_floating_preview_for_path(path, true)
                } else {
                    let mut effects = self.open_inline_preview_for_path(path, true);
                    effects.push(self.state_update_effect());
                    effects.push(HostEffect::ResizePanel);
                    effects
                }
            }
            UiToHost::CancelPreviewHydration => self.handle_cancel_preview_hydration(),
            UiToHost::OpenSettings { tab } => {
                self.dismiss_transient_state();
                self.pending_snippet_prefill = None;
                vec![
                    HostEffect::HideFloatingPreview,
                    HostEffect::HidePanel,
                    HostEffect::OpenSettingsWindow(tab),
                    HostEffect::RefreshSettingsProbes,
                ]
            }
            UiToHost::OpenSnippetsWithPrefill { content } => {
                self.dismiss_transient_state();
                self.pending_snippet_prefill = (!content.is_empty()).then_some(content);
                vec![
                    HostEffect::HideFloatingPreview,
                    HostEffect::HidePanel,
                    HostEffect::OpenSettingsWindow(Some("snippets".to_string())),
                    self.settings_snapshot_effect(),
                    HostEffect::RefreshSettingsProbes,
                ]
            }
            UiToHost::RequestSettingsSnapshot => {
                vec![
                    self.settings_snapshot_effect(),
                    HostEffect::RefreshSettingsProbes,
                ]
            }
            UiToHost::StripCapturedContext => {
                self.captured_context = None;
                self.mark_clipboard_consumed_or_stripped();
                vec![self.state_update_effect(), HostEffect::ResizePanel]
            }
            UiToHost::SetThemeMode { mode } => {
                self.settings.set_theme_mode(&mode);
                let dark = self.effective_dark_mode();
                let mut effects = self.persist_settings();
                effects.push(HostEffect::UpdateTheme(dark));
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects
            }
            UiToHost::SetLocale { locale } => {
                let clean = crate::i18n::normalize_setting(locale.as_deref());
                self.settings.locale = clean.clone();
                self.locale = if clean.is_none() && !self.system_locale.trim().is_empty() {
                    self.system_locale.clone()
                } else {
                    crate::i18n::AppLocale::resolve(clean.as_deref(), &self.system_locale)
                        .bcp47_region()
                        .to_string()
                };
                let mut effects = self.persist_settings();
                self.refresh_results();
                effects.push(HostEffect::UpdateLocale(self.is_zh()));
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(
                    self.t("已更新界面语言", "Updated display language"),
                ));
                effects
            }
            UiToHost::SetShowRecentFiles { enabled } => {
                self.settings.show_recent_files = enabled;
                let mut effects = self.persist_settings();
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects
            }
            UiToHost::ImportMigration { path } => {
                match path.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
                    Some(raw_path) => self.apply_migration_from_path(Path::new(raw_path)),
                    None => vec![HostEffect::PickMigrationImport],
                }
            }
            UiToHost::ExportConfigBundle { path } => {
                match path.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
                    Some(raw_path) => self.export_config_bundle_to_path(Path::new(raw_path)),
                    None => vec![HostEffect::PickMigrationExport],
                }
            }
            UiToHost::SetLaunchAtLogin { enabled } => match set_launch_at_login_background(enabled)
            {
                Ok(()) => {
                    let mut effects = vec![toast_info(if enabled {
                        self.t("已开启开机自启动", "Enabled launch at sign-in")
                    } else {
                        self.t("已关闭开机自启动", "Disabled launch at sign-in")
                    })];
                    self.push_settings_snapshot_into(&mut effects);
                    effects
                }
                Err(err) => {
                    let msg = if self.is_zh() {
                        format!("更新开机自启动失败：{err}")
                    } else {
                        format!("Failed to update launch at sign-in: {err}")
                    };
                    let mut effects = vec![toast_error(msg)];
                    self.push_settings_snapshot_into(&mut effects);
                    effects
                }
            },
            UiToHost::SetClipboardConfig { enabled, limit } => {
                self.settings.set_clipboard_config(enabled, limit);
                self.clipboard.set_limit(self.settings.clipboard_limit);
                let _ = self.clipboard.save();
                let mut effects = self.persist_settings();
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects
            }
            UiToHost::ClipboardAction { action, id } => self.handle_clipboard_action(&action, id),
            UiToHost::SetSelectionEnabled { enabled } => {
                self.settings.selection_enabled = enabled;
                if !enabled
                    && matches!(
                        self.captured_context,
                        Some(
                            CapturedContext::SelectedText { .. }
                                | CapturedContext::SelectedFiles { .. }
                        )
                    )
                {
                    self.captured_context = None;
                }
                let mut effects = self.persist_settings();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects
            }
            UiToHost::SetBookmarksEnabled { enabled } => {
                self.settings.bookmarks_enabled = enabled;
                self.bookmarks.set_enabled(enabled);
                let mut effects = self.persist_settings();
                if enabled {
                    effects.push(HostEffect::RefreshBookmarks);
                }
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects
            }
            UiToHost::SetCurrencyAutoRefresh { enabled } => {
                self.settings.currency_auto_refresh = enabled;
                self.currency_store.set_auto_refresh(enabled);
                let mut effects = self.persist_settings();
                effects.push(self.settings_snapshot_effect());
                effects
            }
            UiToHost::RefreshCurrencyRates => vec![HostEffect::RefreshCurrencyRates],
            UiToHost::SaveSnippet {
                id,
                title,
                alias,
                content,
                pinned_to_home,
            } => {
                match self
                    .snippets
                    .upsert(id.as_deref(), &title, &alias, &content, pinned_to_home)
                {
                    Ok(saved) => {
                        self.pending_snippet_prefill = None;
                        self.refresh_results();
                        vec![
                            self.state_update_effect(),
                            self.settings_snapshot_effect(),
                            toast_info(if self.is_zh() {
                                format!("已保存短语 '{}'", saved.alias)
                            } else {
                                format!("Saved snippet '{}'", saved.alias)
                            }),
                        ]
                    }
                    Err(err) => vec![
                        self.settings_snapshot_effect(),
                        toast_error(err.to_string()),
                    ],
                }
            }
            UiToHost::DeleteSnippet { id } => match self.snippets.delete(&id) {
                Ok(true) => {
                    self.refresh_results();
                    vec![
                        self.state_update_effect(),
                        self.settings_snapshot_effect(),
                        toast_info(self.t("已删除短语", "Deleted snippet")),
                    ]
                }
                Ok(false) => vec![toast_error(self.t("未找到该短语", "Snippet not found"))],
                Err(err) => vec![toast_error(err.to_string())],
            },
            UiToHost::ToggleSnippetPin { id } => match self.snippets.toggle_pin(&id) {
                Ok(_) => {
                    self.refresh_results();
                    vec![self.state_update_effect(), self.settings_snapshot_effect()]
                }
                Err(err) => vec![toast_error(err.to_string())],
            },
            UiToHost::PickFolderFor { target } => vec![HostEffect::PickFolderFor(target)],
            UiToHost::PickFileForDiagnosis => vec![HostEffect::PickFileForDiagnosis],
            UiToHost::ApplyIndexScope { scope } => vec![HostEffect::ApplyIndexScope(scope)],
            UiToHost::TriggerReindex => vec![HostEffect::TriggerReindex],
            UiToHost::VolumeAction { action, path } => self.handle_volume_action(&action, &path),
            UiToHost::RemoveQuickSwitchPin { path } => {
                let target_key = quick_switch_dedupe_key(&path);
                self.settings
                    .quick_switch_folders
                    .retain(|item| quick_switch_dedupe_key(&item.path) != target_key);
                let mut effects = self.persist_settings();
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(
                    self.t("已移除快速切换置顶目录", "Removed Quick Switch pin"),
                ));
                effects
            }
            UiToHost::AddQuickSwitchPin { path, name } => {
                if !self
                    .settings
                    .add_quick_switch_pin(PathBuf::from(&path), name)
                {
                    return vec![toast_error(
                        self.t("文件夹路径不能为空", "Folder path cannot be empty"),
                    )];
                }
                let mut effects = self.persist_settings();
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(
                    self.t("已置顶到快速切换", "Pinned folder for Quick Switch"),
                ));
                effects
            }
            UiToHost::SaveAiProvider {
                id,
                name,
                base_url,
                model,
                api_format,
                api_key,
                clear_api_key,
                set_active,
            } => self.handle_save_ai_provider(
                id,
                name,
                base_url,
                model,
                api_format,
                api_key,
                clear_api_key,
                set_active,
            ),
            UiToHost::DeleteAiProvider { id } => {
                let removed = self.settings.delete_ai_provider(&id);
                let _ = self.secrets.remove_secret(&ai_provider_secret_key(&id));
                let mut effects = self.persist_settings();
                effects.push(self.settings_snapshot_effect());
                if removed {
                    effects.push(toast_info(
                        self.t("已移除 AI 服务商", "Removed AI provider"),
                    ));
                }
                effects
            }
            UiToHost::SetTranslationTargetLang { lang } => {
                self.settings.set_translation_target_lang(&lang);
                let mut effects = self.persist_settings();
                effects.push(self.settings_snapshot_effect());
                effects
            }
            UiToHost::TestAiProvider { id } => self.handle_test_ai_provider(&id),
            UiToHost::FetchAiModels { base_url, api_key } => {
                let resolved_key = api_key
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .or_else(|| self.find_secret_for_base_url(&base_url));
                vec![HostEffect::FetchAiModels {
                    base_url,
                    api_key: resolved_key,
                }]
            }
            UiToHost::RunAiPrompt {
                mode,
                text,
                target_lang,
            } => self.handle_run_ai_prompt(mode, text, target_lang),
            UiToHost::CancelAiPrompt => {
                self.cancel_ai_prompt();
                self.ai_card_open = false;
                vec![
                    HostEffect::SendToUi(HostToUi::AiStreamUpdate(TranslationStateView {
                        status: "cancelled".to_string(),
                        ..TranslationStateView::default()
                    })),
                    HostEffect::ResizePanel,
                ]
            }
            UiToHost::ApplyAiResult { action, text } => self.handle_apply_ai_result(&action, text),
            UiToHost::SetScriptsConfig { enabled, folder } => {
                self.settings.scripts_enabled = enabled;
                self.settings.scripts_folder = folder
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from);
                self.rescan_scripts();
                let mut effects = self.persist_settings();
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects
            }
            UiToHost::RefreshScripts => {
                self.rescan_scripts();
                self.refresh_results();
                let count = self.scripts.entries().len();
                vec![
                    self.state_update_effect(),
                    self.settings_snapshot_effect(),
                    toast_info(if self.is_zh() {
                        format!("已加载 {count} 个脚本")
                    } else {
                        format!("Loaded {count} scripts")
                    }),
                ]
            }
            UiToHost::OpenDataDir => vec![HostEffect::OpenDataDir(self.data_dir.clone())],
            UiToHost::SetMftAcceleration { enabled } => {
                self.settings.mft_acceleration_enabled = enabled;
                let mut effects = self.persist_settings();
                effects.push(self.settings_snapshot_effect());
                effects.push(HostEffect::RefreshSettingsProbes);
                effects.push(toast_info(if enabled {
                    self.t(
                        "已启用 NTFS MFT 快速索引（免提权）",
                        "Enabled opt-in NTFS MFT indexing (non-elevated)",
                    )
                } else {
                    self.t("已禁用 NTFS MFT 快速索引", "Disabled NTFS MFT indexing")
                }));
                effects
            }
            UiToHost::SetGemmaSemanticEnabled { enabled } => {
                self.settings.gemma_semantic_enabled = enabled;
                self.sync_engine_embedding_config();
                let mut effects = self.persist_settings();
                effects.push(self.settings_snapshot_effect());
                effects.push(HostEffect::RefreshSettingsProbes);
                effects.push(toast_info(if enabled {
                    self.t(
                        "已启用本地 EmbeddingGemma 2 语义搜索",
                        "Enabled local EmbeddingGemma 2 semantic search",
                    )
                } else {
                    self.t("已禁用本地语义搜索", "Disabled local semantic search")
                }));
                effects
            }
            UiToHost::RefreshGemmaStatus => {
                vec![
                    self.settings_snapshot_effect(),
                    HostEffect::RefreshSettingsProbes,
                ]
            }
            UiToHost::DownloadGemmaAssets { include_projector } => {
                if self.gemma_downloading {
                    return vec![toast_info(self.t(
                        "EmbeddingGemma 2 模型正在下载中",
                        "EmbeddingGemma 2 download already in progress",
                    ))];
                }
                self.gemma_downloading = true;
                self.gemma_progress_pct = Some(0);
                self.gemma_status_msg = Some(
                    self.t(
                        "正在开始下载 EmbeddingGemma 2…",
                        "Starting EmbeddingGemma 2 download...",
                    )
                    .to_string(),
                );
                self.gemma_cancel = Arc::new(AtomicBool::new(false));
                let cancel = Arc::clone(&self.gemma_cancel);
                vec![
                    self.settings_snapshot_effect(),
                    HostEffect::StartGemmaDownload {
                        include_projector,
                        mirror: self.settings.effective_gemma_mirror().to_string(),
                        cancel,
                    },
                ]
            }
            UiToHost::CancelGemmaDownload => {
                self.gemma_cancel.store(true, Ordering::Release);
                if self.gemma_downloading {
                    self.gemma_status_msg = Some(
                        self.t("正在取消下载…", "Cancelling download...")
                            .to_string(),
                    );
                }
                vec![self.settings_snapshot_effect()]
            }
            UiToHost::TriggerGemmaIndex => {
                if self.gemma_indexing {
                    return vec![toast_info(self.t(
                        "语义索引正在建立中",
                        "Semantic indexing already in progress",
                    ))];
                }
                self.gemma_indexing = true;
                self.gemma_status_msg = Some(
                    if self.settings.embedding_backend == "local_openai" {
                        self.t(
                            "正在通过本地 OpenAI 服务建立语义索引…",
                            "Indexing semantic embeddings via local OpenAI...",
                        )
                    } else {
                        self.t(
                            "正在校验 EmbeddingGemma 2 模型文件并建立索引…",
                            "Verifying EmbeddingGemma 2 assets and indexing...",
                        )
                    }
                    .to_string(),
                );
                vec![
                    self.settings_snapshot_effect(),
                    HostEffect::TriggerGemmaIndex,
                ]
            }
            UiToHost::OpenGemmaDir => vec![HostEffect::OpenGemmaDir(self.gemma_home_dir())],
            UiToHost::SetEmbeddingConfig {
                backend,
                local_openai_url,
                local_openai_model,
                gemma_mirror,
            } => {
                let prev_url = self.settings.local_openai_url.clone();
                let prev_model = self.settings.local_openai_model.clone();
                self.settings.set_embedding_config(
                    &backend,
                    &local_openai_url,
                    &local_openai_model,
                    &gemma_mirror,
                );
                if self.settings.local_openai_url != prev_url
                    || self.settings.local_openai_model != prev_model
                {
                    self.local_openai_test_result = None;
                }
                self.sync_engine_embedding_config();
                self.refresh_gemma_cache();
                let mut effects = self.persist_settings();
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(
                    self.t("已更新语义模型设置", "Updated embedding settings"),
                ));
                effects
            }
            UiToHost::TestLocalOpenAiEmbedding { url, model } => {
                self.local_openai_test_result = Some(
                    self.t(
                        "正在测试本地 Embedding 服务…",
                        "Testing local embedding endpoint...",
                    )
                    .to_string(),
                );
                vec![
                    self.settings_snapshot_effect(),
                    HostEffect::TestLocalOpenAiEmbedding { url, model },
                ]
            }
            UiToHost::ImportOfflineGemmaFile => {
                if self.gemma_downloading {
                    return vec![toast_info(self.t(
                        "EmbeddingGemma 2 模型正在下载中",
                        "EmbeddingGemma 2 download already in progress",
                    ))];
                }
                vec![HostEffect::PickOfflineGemmaFile]
            }
            UiToHost::SetAutoCheckUpdates { enabled } => {
                self.settings.auto_check_updates = enabled;
                let mut effects = self.persist_settings();
                self.push_settings_snapshot_into(&mut effects);
                effects
            }
            UiToHost::SetUpdateChannel { channel } => {
                self.settings.update_channel = channel;
                self.update_status = UpdateStatusView::default();
                self.update_manifest = None;
                let mut effects = self.persist_settings();
                effects.push(self.settings_snapshot_effect());
                let msg = match channel {
                    UpdateChannel::Stable => self.t(
                        "已切换为稳定版更新通道",
                        "Switched to Stable update channel",
                    ),
                    UpdateChannel::Prerelease => self.t(
                        "已切换为预发布版更新通道",
                        "Switched to Pre-release update channel",
                    ),
                };
                effects.push(toast_info(msg));
                effects
            }
            UiToHost::CheckForUpdates => {
                if self.update_status.state == "checking"
                    || self.update_status.state == "downloading"
                {
                    return vec![self.settings_snapshot_effect()];
                }
                self.update_status.state = "checking".to_string();
                self.update_status.error = None;
                vec![self.settings_snapshot_effect(), HostEffect::CheckForUpdates]
            }
            UiToHost::DownloadVerifiedUpdate => {
                if self.update_status.state == "downloading" {
                    return vec![toast_info(
                        self.t("正在下载更新中", "Update download already in progress"),
                    )];
                }
                let Some(manifest) = self.update_manifest.clone() else {
                    return vec![toast_error(self.t(
                        "请先检查更新后再下载安装包",
                        "Check for updates first before downloading",
                    ))];
                };
                self.update_status.state = "downloading".to_string();
                self.update_status.error = None;
                self.update_status.sha256_verified = false;
                self.update_status.installer_path = None;
                self.update_cancel = Arc::new(AtomicBool::new(false));
                vec![
                    self.settings_snapshot_effect(),
                    HostEffect::DownloadVerifiedUpdate {
                        manifest,
                        dest_dir: self.data_dir.join("Updates"),
                        cancel: Arc::clone(&self.update_cancel),
                    },
                ]
            }
            UiToHost::OpenReleasesPage => {
                vec![HostEffect::OpenUrl(RELEASES_PAGE_URL.to_string())]
            }
            UiToHost::LaunchVerifiedUpdate => {
                let Some(path) = self.update_status.installer_path.clone() else {
                    return vec![toast_error(self.t(
                        "请先下载并校验更新安装包",
                        "Download and verify an update installer first",
                    ))];
                };
                let Some(expected_sha256) = self.update_status.expected_sha256.clone() else {
                    return vec![toast_error(self.t(
                        "缺少安装包校验 SHA-256",
                        "Missing expected SHA-256 for installer",
                    ))];
                };
                if !self.update_status.sha256_verified {
                    return vec![toast_error(self.t(
                        "安装包 SHA-256 尚未校验通过",
                        "Installer SHA-256 has not been verified",
                    ))];
                }
                vec![HostEffect::LaunchVerifiedUpdate {
                    path: PathBuf::from(path),
                    expected_sha256,
                }]
            }
            UiToHost::SetExplorerQuicklookEnabled { enabled } => {
                self.settings.explorer_quicklook_enabled = enabled;
                let mut effects = self.persist_settings();
                effects.push(HostEffect::SyncQuickLookHook(enabled));
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(if enabled {
                    self.t(
                        "已启用资源管理器空格快速预览",
                        "Enabled Explorer Quick Look",
                    )
                } else {
                    self.t(
                        "已禁用资源管理器空格快速预览",
                        "Disabled Explorer Quick Look",
                    )
                }));
                effects
            }
            UiToHost::SetIndexingPaused { paused } => {
                self.engine.set_indexing_paused(paused);
                let mut effects = vec![
                    self.state_update_effect(),
                    self.settings_snapshot_effect(),
                    toast_info(if paused {
                        self.t("已暂停后台索引", "Paused background indexing")
                    } else {
                        self.t("已恢复后台索引", "Resumed background indexing")
                    }),
                ];
                if !paused {
                    self.refresh_results();
                    effects[0] = self.state_update_effect();
                }
                effects
            }
            UiToHost::RestartWatcher => {
                self.engine.restart_watcher();
                vec![
                    self.state_update_effect(),
                    self.settings_snapshot_effect(),
                    toast_info(self.t("正在重启文件监听服务…", "Restarting file watcher...")),
                ]
            }
            UiToHost::RequestContentScopePreview { scope } => {
                vec![HostEffect::RequestContentScopePreview(scope)]
            }
            UiToHost::SubmitScriptArgument {
                script_id,
                argument,
            } => self.handle_submit_script_argument(&script_id, argument),
            UiToHost::StartPanelDrag => vec![HostEffect::StartPanelDrag],
            UiToHost::ResetPanelPosition => vec![HostEffect::ResetPanelPosition],
            UiToHost::StartFileDrag { index } => self.handle_start_file_drag(index),
            UiToHost::SaveCustomQuicklink {
                id,
                name,
                keyword,
                url_template,
                pinned,
            } => self.handle_save_custom_quicklink(id, name, keyword, url_template, pinned),
            UiToHost::DeleteCustomQuicklink { id } => self.handle_delete_custom_quicklink(&id),
            UiToHost::ToggleCustomQuicklinkPin { id } => {
                self.handle_toggle_custom_quicklink_pin(&id)
            }
            UiToHost::UnpinApp { path } => self.handle_unpin_app(&path),
            UiToHost::OpenAgentWindow { initial_prompt } => {
                self.dismiss_transient_state();
                vec![
                    HostEffect::HidePanel,
                    HostEffect::OpenAgentWindow {
                        select_session_id: None,
                        initial_prompt,
                    },
                ]
            }
            UiToHost::PromoteQaToAgent => {
                let mut select_sid = None;
                if let Some(snap) = self.last_transient_qa.take()
                    && let Ok(rt) = self.ensure_agent_runtime()
                    && let Ok(detail) = rt.store().promote_transient_turn(&snap)
                {
                    select_sid = Some(detail.session.id);
                }
                self.pending_agent_session_id = select_sid.clone();
                self.dismiss_transient_state();
                vec![
                    HostEffect::HidePanel,
                    HostEffect::OpenAgentWindow {
                        select_session_id: select_sid,
                        initial_prompt: None,
                    },
                ]
            }
            UiToHost::AgentWindowReady => {
                let ws = self
                    .scope_stack
                    .last()
                    .map(|s| s.path.clone())
                    .or_else(|| {
                        lumen::agent::policy::user_home_dir()
                            .map(|p| p.to_string_lossy().into_owned())
                    })
                    .unwrap_or_default();
                let active_id = self.settings.active_ai_provider().map(|p| p.id.as_str());
                let providers = self
                    .settings
                    .ai_providers
                    .iter()
                    .map(|p| TranslationProviderView {
                        id: p.id.clone(),
                        name: p.name.clone(),
                        base_url: p.base_url.clone(),
                        model: p.model.clone(),
                        api_format: p.resolved_api_format().to_string(),
                        has_api_key: self.secrets.has_secret(&ai_provider_secret_key(&p.id)),
                        active: active_id == Some(p.id.as_str()),
                    })
                    .collect();
                vec![HostEffect::SendToAgent(HostToUi::AgentInitState {
                    dark_mode: self.effective_dark_mode(),
                    locale: self.locale.clone(),
                    workspace_dir: ws,
                    approval_policy: crate::settings::normalize_agent_approval_policy(
                        &self.settings.agent_approval_policy,
                    )
                    .to_string(),
                    thinking_level: crate::settings::normalize_agent_thinking_level(
                        &self.settings.agent_thinking_level,
                    )
                    .to_string(),
                    providers,
                    selected_provider_id: self
                        .settings
                        .agent_provider_id
                        .clone()
                        .or_else(|| active_id.map(str::to_owned)),
                    selected_model_override: self.settings.agent_model_override.clone(),
                    select_session_id: self.pending_agent_session_id.take(),
                })]
            }
            UiToHost::AgentRpc {
                request_id,
                payload_json,
            } => match self.ensure_agent_runtime() {
                Ok(rt) => match rt.handle_rpc_json(&payload_json) {
                    Ok(val) => vec![HostEffect::SendToAgent(HostToUi::AgentRpcReply {
                        request_id,
                        result_json: Some(val.to_string()),
                        error: None,
                    })],
                    Err(err) => vec![HostEffect::SendToAgent(HostToUi::AgentRpcReply {
                        request_id,
                        result_json: None,
                        error: Some(err.to_string()),
                    })],
                },
                Err(err) => vec![HostEffect::SendToAgent(HostToUi::AgentRpcReply {
                    request_id,
                    result_json: None,
                    error: Some(err.to_string()),
                })],
            },
            UiToHost::AgentStartRun {
                session_id,
                prompt,
                workspace_dir,
                active_skill,
            } => vec![HostEffect::StartAgentWorkspaceRun {
                session_id,
                prompt,
                workspace_dir,
                active_skill,
            }],
            UiToHost::AgentApprove {
                run_id,
                approval_id,
                decision,
                note,
            } => {
                if let Ok(rt) = self.ensure_agent_runtime() {
                    let kind = match decision.as_str() {
                        "allow_once" => lumen::agent::types::ApprovalDecisionKind::AllowOnce,
                        "allow_session" => lumen::agent::types::ApprovalDecisionKind::AllowSession,
                        "ran_in_terminal" => {
                            lumen::agent::types::ApprovalDecisionKind::RanInTerminal
                        }
                        _ => lumen::agent::types::ApprovalDecisionKind::Deny,
                    };
                    let _ = rt.submit_approval(&lumen::agent::types::ApprovalSubmission {
                        run_id,
                        approval_id,
                        decision: kind,
                        note,
                    });
                }
                Vec::new()
            }
            UiToHost::AgentCancel { run_id } => {
                if let Ok(rt) = self.ensure_agent_runtime() {
                    let _ = rt.cancel_run(&run_id);
                }
                Vec::new()
            }
            UiToHost::AgentPickWorkspace => vec![HostEffect::PickAgentWorkspaceFolder],
            UiToHost::AgentSetApprovalPolicy { policy } => {
                self.settings.agent_approval_policy =
                    crate::settings::normalize_agent_approval_policy(&policy).to_string();
                self.persist_settings()
            }
            UiToHost::AgentSetThinkingLevel { level } => {
                self.settings.agent_thinking_level =
                    crate::settings::normalize_agent_thinking_level(&level).to_string();
                self.persist_settings()
            }
            UiToHost::AgentSelectModel {
                provider_id,
                model_override,
            } => {
                self.settings.agent_provider_id = provider_id
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                self.settings.agent_model_override = model_override
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                self.persist_settings()
            }
            UiToHost::AgentOpenTerminal { command, cwd } => {
                vec![HostEffect::LaunchAgentTerminal { command, cwd }]
            }
        }
    }

    /// Lazily initializes the shared Rust Pi-style Agent runtime backed by `<data_dir>/agent/agent.db`.
    pub fn ensure_agent_runtime(&mut self) -> anyhow::Result<Arc<lumen::agent::AgentRuntime>> {
        if let Some(rt) = &self.agent_runtime {
            return Ok(Arc::clone(rt));
        }
        let agent_home = self.data_dir.join("agent");
        let agent_db = agent_home.join("agent.db");
        let scripts_dir = self.settings.scripts_folder.as_ref().map(PathBuf::from);
        let runtime = lumen::agent::AgentRuntime::open(lumen::agent::AgentRuntimeConfig {
            agent_db_path: agent_db,
            index_db_path: Some(self.engine.db_path().to_path_buf()),
            agent_home_dir: agent_home,
            scripts_dir,
            remote_transport: Some(Arc::new(crate::agent_window::WinHttpAgentTransport)),
        })?;
        let arc = Arc::new(runtime);
        self.agent_runtime = Some(Arc::clone(&arc));
        Ok(arc)
    }

    pub fn active_agent_provider(&self) -> Option<lumen::agent::types::AgentProviderConfig> {
        let cfg = self
            .settings
            .agent_provider_id
            .as_deref()
            .and_then(|pid| self.settings.ai_providers.iter().find(|p| p.id == pid))
            .or_else(|| self.settings.active_ai_provider())?;
        let secret_key = ai_provider_secret_key(&cfg.id);
        let api_key = self.secrets.get_secret(&secret_key).ok().flatten();
        let model = self
            .settings
            .agent_model_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&cfg.model)
            .to_string();
        Some(lumen::agent::types::AgentProviderConfig {
            id: cfg.id.clone(),
            name: cfg.name.clone(),
            base_url: cfg.base_url.clone(),
            model,
            api_key,
            api_format: crate::settings::parse_provider_api_format(&cfg.api_format),
        })
    }

    pub fn set_last_transient_qa(
        &mut self,
        snap: Option<lumen::agent::types::TransientTurnSnapshot>,
    ) {
        self.last_transient_qa = snap;
    }

    pub fn shutdown_agent_runtime(&mut self) {
        if let Some(rt) = self.agent_runtime.take() {
            rt.cancel_all_and_wait();
        }
    }

    fn handle_query_changed(
        &mut self,
        query: String,
        scope_stack: Vec<ScopeBreadcrumb>,
        mode: Option<String>,
    ) -> Vec<HostEffect> {
        self.query = query;
        self.scope_stack = scope_stack;
        self.mode = mode;
        self.ai_card_open = false;
        self.script_card_open = false;
        let mut effects = Vec::new();
        if matches!(self.overlay, OverlayState::ContextMenu { .. }) {
            self.overlay = OverlayState::None;
            self.context_items.clear();
            effects.push(HostEffect::SendToUi(HostToUi::ContextMenuUpdate {
                open: false,
                items: Vec::new(),
            }));
        }
        let search_gen = self.next_search_gen();
        self.refresh_results_with_options(true, true);
        self.selected_index = 0;

        if matches!(self.overlay, OverlayState::InlinePreview { .. }) {
            effects.extend(self.refresh_inline_preview_for_selection());
        } else {
            self.cancel_preview_render();
        }
        if let Some(async_effect) = self.build_schedule_async_search_effect(search_gen) {
            effects.push(async_effect);
        }
        effects.push(self.state_update_effect());
        effects.push(HostEffect::ResizePanel);
        effects
    }

    fn build_schedule_async_search_effect(&self, generation: u64) -> Option<HostEffect> {
        let state = QueryState {
            query: self.query.clone(),
            scope_stack: self.scope_stack.clone(),
            mode: self.mode.clone(),
        };
        let has_missing_icons = self.results.iter().any(|row| {
            row.icon_data_uri.is_none()
                && matches!(
                    row.kind,
                    ResultKind::File | ResultKind::QuickSwitchFolder | ResultKind::App
                )
        });
        let has_lane2_work =
            plan_lane2_query(&state, &self.settings, self.captured_context.as_ref()).is_some();
        if !has_missing_icons && !has_lane2_work {
            return None;
        }
        Some(HostEffect::ScheduleAsyncSearch {
            generation,
            state,
            lane1_rows: self.results.clone(),
            settings: self.settings.clone(),
            captured_context: self.captured_context.clone(),
            locale: self.locale.clone(),
            frecency: self.frecency.clone(),
            now_ms: current_unix_ms(),
        })
    }

    /// Processes a background Lane 2 search or icon-hydration event on the UI thread,
    /// discarding any event whose `generation` no longer matches `self.search_gen`.
    pub fn handle_search_worker_event(&mut self, event: SearchWorkerEvent) -> Vec<HostEffect> {
        let current_gen = self.search_gen.load(Ordering::Acquire);
        match event {
            SearchWorkerEvent::IconsPatched { generation, icons } => {
                if generation != current_gen || icons.is_empty() {
                    return Vec::new();
                }
                let mut applied = Vec::new();
                for (row_id, uri) in icons {
                    let mut matched = false;
                    for row in &mut self.results {
                        if row.id == row_id {
                            row.icon_data_uri = Some(uri.clone());
                            matched = true;
                        }
                    }
                    if matched {
                        applied.push((row_id, uri));
                    }
                }
                if applied.is_empty() {
                    Vec::new()
                } else {
                    vec![HostEffect::SendToUi(HostToUi::IconsPatched {
                        icons: applied,
                    })]
                }
            }
            SearchWorkerEvent::ResultsReady {
                generation,
                mut rows,
            } => {
                if generation != current_gen {
                    return Vec::new();
                }
                for row in &mut rows {
                    if row.icon_data_uri.is_none()
                        && let Some(existing) = self
                            .results
                            .iter()
                            .find(|r| r.id == row.id && r.icon_data_uri.is_some())
                    {
                        row.icon_data_uri = existing.icon_data_uri.clone();
                    }
                }
                self.results = rows;
                if self.results.is_empty() {
                    self.selected_index = 0;
                } else if self.selected_index >= self.results.len() {
                    self.selected_index = self.results.len() - 1;
                }
                let mut effects = Vec::new();
                if matches!(self.overlay, OverlayState::InlinePreview { .. }) {
                    effects.extend(self.refresh_inline_preview_for_selection());
                }
                effects.push(self.state_update_effect());
                effects.push(HostEffect::ResizePanel);
                effects
            }
        }
    }

    fn record_frecency_key(&mut self, key: &str) {
        if key.trim().is_empty() {
            return;
        }
        self.frecency.record_activation(key, current_unix_ms());
        let _ = self.frecency.save();
    }

    fn record_frecency_for_row(&mut self, row: &ResultRow) {
        if let Some(key) = frecency_key_for_row(row) {
            self.frecency.record_activation(key, current_unix_ms());
            let _ = self.frecency.save();
        }
    }

    fn handle_move_selection(&mut self, delta: i32) -> Vec<HostEffect> {
        if !self.results.is_empty() {
            let max_idx = self.results.len() as isize - 1;
            let next = (self.selected_index as isize + delta as isize).clamp(0, max_idx) as usize;
            self.selected_index = next;
        }
        let mut effects = Vec::new();
        if matches!(self.overlay, OverlayState::InlinePreview { .. }) {
            effects.extend(self.refresh_inline_preview_for_selection());
        } else if self.floating_preview_open {
            if let Some(path) = self.selected_preview_path() {
                self.preview_sheet_index = 0;
                self.preview_pdf_page = 0;
                effects.extend(self.open_floating_preview_with_debounce(path, false, false, 75));
            } else {
                self.cancel_preview_render();
                self.floating_preview_open = false;
                self.floating_preview_state = PreviewUiState::Hidden;
                self.floating_preview_from_explorer = false;
                effects.push(HostEffect::HideFloatingPreview);
            }
        }
        if self.is_clipboard_panel_mode()
            && let Some(row) = self.results.get(self.selected_index)
            && row.kind == ResultKind::ClipboardItem
        {
            let safe_id: String = row
                .id
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect();
            let token = format!("res/cb-{safe_id}");
            let already_cached = !safe_id.is_empty()
                && self
                    .preview_registry
                    .lock()
                    .ok()
                    .is_some_and(|reg| reg.get(&token).is_some());
            if !already_cached
                && let Some(item) = self.clipboard.get_item(&row.id)
                && (item.kind == "image"
                    || (item.kind == "files"
                        && item.paths.len() == 1
                        && clipboard_image_mime_for_path(Path::new(&item.paths[0])).is_some()))
            {
                effects.push(self.state_update_effect());
            }
        }
        effects.push(HostEffect::PushSelectionUpdate(self.selected_index));
        effects
    }

    fn handle_activate(&mut self, index: usize, alternate: bool) -> Vec<HostEffect> {
        let Some(row) = self.results.get(index).cloned() else {
            return Vec::new();
        };

        if let Some(dialog) = self.active_dialog.clone()
            && !alternate
            && matches!(row.kind, ResultKind::QuickSwitchFolder | ResultKind::File)
            && let Some(path_str) = row.path.as_deref()
        {
            let is_dir = row_is_directory(&row, path_str);
            self.record_frecency_key(path_str);
            return self.execute_quick_switch_target(dialog, path_str, is_dir);
        }

        if row.kind == ResultKind::QuickSwitchFolder
            && !alternate
            && let Some(path_str) = row.path.as_deref()
        {
            self.record_frecency_key(path_str);
            return self.handle_push_folder_scope(path_str.to_string(), row.title);
        }

        let outcome = activate_result_localized(
            &row,
            self.settings.default_file_action,
            alternate,
            self.is_zh(),
        );
        if outcome.is_ok() {
            self.record_frecency_for_row(&row);
        }
        self.apply_action_outcome(outcome)
    }

    fn handle_run_quick_action(&mut self, action_id: &str) -> Vec<HostEffect> {
        let Some(row) = self.results.get(self.selected_index).cloned() else {
            return Vec::new();
        };
        if !matches!(
            row.kind,
            ResultKind::File | ResultKind::App | ResultKind::QuickSwitchFolder
        ) {
            return Vec::new();
        }
        let target = row.path.as_deref().unwrap_or(row.title.as_str());
        match action_id.trim() {
            "copy_name" => {
                let text = if row.kind == ResultKind::App && !row.title.trim().is_empty() {
                    row.title.trim().to_string()
                } else {
                    extract_copy_name(target)
                };
                if text.trim().is_empty() {
                    return Vec::new();
                }
                self.apply_action_outcome(Ok(ActionOutcome::CopyText {
                    toast: format_copied_toast(&text, self.is_zh()),
                    text,
                }))
            }
            "copy_path" => self.dispatch_action("copy_path", target),
            _ => Vec::new(),
        }
    }

    fn handle_toggle_context_menu(&mut self) -> Vec<HostEffect> {
        if matches!(self.overlay, OverlayState::ContextMenu { .. }) {
            self.overlay = OverlayState::None;
            self.context_items.clear();
            return vec![
                HostEffect::SendToUi(HostToUi::ContextMenuUpdate {
                    open: false,
                    items: Vec::new(),
                }),
                self.state_update_effect(),
                HostEffect::ResizePanel,
            ];
        }
        self.open_context_menu_for_index(self.selected_index)
    }

    fn handle_open_context_menu_at(&mut self, index: usize) -> Vec<HostEffect> {
        self.open_context_menu_for_index(index)
    }

    fn open_context_menu_for_index(&mut self, index: usize) -> Vec<HostEffect> {
        let Some(row) = self.results.get(index).cloned() else {
            return Vec::new();
        };
        self.selected_index = index;
        let app_pinned = row.kind == ResultKind::App
            && row
                .path
                .as_deref()
                .is_some_and(|p| self.settings.is_app_pinned(Path::new(p)));
        let items = build_context_actions_for_locale_with_pin(
            &row,
            self.settings.default_file_action,
            self.locale(),
            app_pinned,
        );
        if items.is_empty() {
            return Vec::new();
        }
        self.overlay = OverlayState::ContextMenu { count: items.len() };
        self.context_items = items.clone();
        vec![
            HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items }),
            self.state_update_effect(),
            HostEffect::ResizePanel,
        ]
    }

    fn handle_run_context_action(&mut self, action_id: String, path: String) -> Vec<HostEffect> {
        if action_id == "open_in_ai_menu" {
            let tools = crate::ai_tools::discover_installed();
            let items = build_open_in_ai_submenu_for_locale(&tools, self.locale());
            self.overlay = OverlayState::ContextMenu { count: items.len() };
            self.context_items = items.clone();
            return vec![
                HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items }),
                self.state_update_effect(),
                HostEffect::ResizePanel,
            ];
        }
        if action_id == "open_in_ai_back" {
            return self.open_context_menu_for_index(self.selected_index);
        }

        self.overlay = OverlayState::None;
        self.context_items.clear();
        let mut effects = vec![HostEffect::SendToUi(HostToUi::ContextMenuUpdate {
            open: false,
            items: Vec::new(),
        })];

        if action_id == "preview" {
            effects.extend(self.open_inline_preview_for_path(path, true));
            effects.push(self.state_update_effect());
            effects.push(HostEffect::ResizePanel);
            return effects;
        }
        if action_id == "scope_into" {
            let name = folder_display_name(&path);
            effects.extend(self.handle_push_folder_scope(path, name));
            return effects;
        }
        if action_id == "search_in_parent" {
            let Some(parent) = Path::new(&path)
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
            else {
                effects.push(self.state_update_effect());
                effects.push(toast_error(
                    self.t("无法确定父目录", "Parent folder unavailable"),
                ));
                return effects;
            };
            let parent_str = parent.to_string_lossy().into_owned();
            let name = folder_display_name(&parent_str);
            effects.extend(self.handle_push_folder_scope(parent_str, name));
            return effects;
        }
        if action_id == "pin_folder" {
            let target_key = quick_switch_dedupe_key(&path);
            if target_key.is_empty() {
                effects.push(self.state_update_effect());
                effects.push(toast_error(
                    self.t("文件夹路径不能为空", "Folder path cannot be empty"),
                ));
                return effects;
            }
            let was_pinned = self
                .settings
                .quick_switch_folders
                .iter()
                .any(|item| item.pinned && quick_switch_dedupe_key(&item.path) == target_key);
            if was_pinned {
                self.settings
                    .quick_switch_folders
                    .retain(|item| quick_switch_dedupe_key(&item.path) != target_key);
                effects.extend(self.persist_settings());
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(
                    self.t("已取消置顶到快速切换", "Unpinned folder from Quick Switch"),
                ));
            } else if self
                .settings
                .add_quick_switch_pin(PathBuf::from(&path), None)
            {
                effects.extend(self.persist_settings());
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(
                    self.t("已置顶到快速切换", "Pinned folder for Quick Switch"),
                ));
            } else {
                effects.push(self.state_update_effect());
                effects.push(toast_error(
                    self.t("文件夹路径不能为空", "Folder path cannot be empty"),
                ));
            }
            effects.push(HostEffect::ResizePanel);
            return effects;
        }
        if action_id == "pin_app" || action_id == "unpin_app" {
            let selected_app = self
                .results
                .get(self.selected_index)
                .filter(|r| r.kind == ResultKind::App)
                .cloned();
            let app_path = selected_app
                .as_ref()
                .and_then(|r| r.path.clone())
                .unwrap_or_else(|| path.clone());
            let app_name = selected_app
                .as_ref()
                .map(|r| r.title.clone())
                .unwrap_or_else(|| folder_display_name(&app_path));
            if action_id == "pin_app" {
                if self.settings.pin_app(&app_name, PathBuf::from(&app_path)) {
                    effects.extend(self.persist_settings());
                    self.refresh_results();
                    effects.push(self.state_update_effect());
                    effects.push(self.settings_snapshot_effect());
                    effects.push(toast_info(
                        crate::i18n::t(self.locale(), "apps.pinned_toast").to_string(),
                    ));
                }
            } else if self.settings.unpin_app(Path::new(&app_path)) {
                effects.extend(self.persist_settings());
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(
                    crate::i18n::t(self.locale(), "apps.unpinned_toast").to_string(),
                ));
            }
            effects.push(HostEffect::ResizePanel);
            return effects;
        }
        if action_id == "activate_snippet" {
            self.record_frecency_key(&path);
            effects.extend(self.activate_snippet_by_id(&path));
            return effects;
        }
        if action_id == "copy_snippet" {
            let snip_id = if self.snippets.get(&path).is_some() {
                path.clone()
            } else {
                self.results
                    .get(self.selected_index)
                    .filter(|r| r.kind == ResultKind::Snippet)
                    .map(|r| r.id.clone())
                    .unwrap_or(path)
            };
            let Some(snippet) = self.snippets.get(&snip_id).cloned() else {
                effects.push(self.state_update_effect());
                effects.push(toast_error(self.t("未找到该短语", "Snippet not found")));
                return effects;
            };
            let safe_clip = read_safe_clipboard_for_snippet();
            let expanded = expand_template_now(&snippet.content, safe_clip.as_deref());
            let _ = self.snippets.note_used(&snippet.id);
            self.record_frecency_key(&snippet.id);
            self.mark_clipboard_consumed_or_stripped();
            let toast_msg = format_copied_toast(&expanded, self.is_zh());
            effects.push(HostEffect::CopyText {
                text: expanded,
                toast_message: Some(toast_msg),
            });
            effects.push(self.state_update_effect());
            effects.push(self.settings_snapshot_effect());
            effects.push(HostEffect::ResizePanel);
            return effects;
        }
        if action_id == "toggle_snippet_pin" {
            let snip_id = if self.snippets.get(&path).is_some() {
                path.clone()
            } else {
                self.results
                    .get(self.selected_index)
                    .filter(|r| r.kind == ResultKind::Snippet)
                    .map(|r| r.id.clone())
                    .unwrap_or(path)
            };
            match self.snippets.toggle_pin(&snip_id) {
                Ok(Some(pinned)) => {
                    self.refresh_results();
                    let msg = if pinned {
                        self.t("已置顶到首页", "Pinned snippet to home")
                    } else {
                        self.t("已取消首页置顶", "Unpinned snippet from home")
                    };
                    effects.push(self.state_update_effect());
                    effects.push(self.settings_snapshot_effect());
                    effects.push(toast_info(msg));
                    effects.push(HostEffect::ResizePanel);
                }
                Ok(None) => {
                    effects.push(self.state_update_effect());
                    effects.push(toast_error(self.t("未找到该短语", "Snippet not found")));
                }
                Err(err) => {
                    effects.push(self.state_update_effect());
                    effects.push(toast_error(err.to_string()));
                }
            }
            return effects;
        }
        if action_id == "manage_snippets" {
            self.dismiss_transient_state();
            self.pending_snippet_prefill = None;
            effects.extend([
                HostEffect::HideFloatingPreview,
                HostEffect::HidePanel,
                HostEffect::OpenSettingsWindow(Some("snippets".to_string())),
                self.state_update_effect(),
                self.settings_snapshot_effect(),
                HostEffect::RefreshSettingsProbes,
            ]);
            return effects;
        }
        if action_id == "copy_clipboard" {
            let selected_row = self
                .results
                .get(self.selected_index)
                .filter(|r| r.kind == ResultKind::ClipboardItem)
                .cloned();
            let lookup_id = selected_row
                .as_ref()
                .map(|r| r.id.clone())
                .unwrap_or_else(|| path.clone());
            if let Some(item) = self.clipboard.get_item(&lookup_id).cloned() {
                let toast_msg = self
                    .t("已复制到剪贴板", "Copied clipboard entry")
                    .to_string();
                self.mark_clipboard_consumed_or_stripped();
                if item.kind != "text" {
                    effects.push(HostEffect::CopyClipboardItem {
                        item,
                        toast_message: Some(toast_msg),
                    });
                } else {
                    let text = item
                        .text
                        .or_else(|| selected_row.as_ref().and_then(|r| r.path.clone()))
                        .unwrap_or(path);
                    effects.push(HostEffect::CopyText {
                        text,
                        toast_message: Some(toast_msg),
                    });
                }
                effects.push(self.state_update_effect());
                return effects;
            }
            let fallback = selected_row
                .and_then(|r| r.path)
                .filter(|p| !p.trim().is_empty())
                .unwrap_or(path);
            if !fallback.trim().is_empty() {
                let toast_msg = self
                    .t("已复制到剪贴板", "Copied clipboard entry")
                    .to_string();
                self.mark_clipboard_consumed_or_stripped();
                effects.push(HostEffect::CopyText {
                    text: fallback,
                    toast_message: Some(toast_msg),
                });
                effects.push(self.state_update_effect());
                return effects;
            }
            effects.push(self.state_update_effect());
            effects.push(toast_error(self.t(
                "该剪贴板条目没有可复制的内容",
                "Clipboard entry has no content to copy",
            )));
            return effects;
        }
        if action_id == "clipboard_save_snippet" {
            let selected_row = self
                .results
                .get(self.selected_index)
                .filter(|r| r.kind == ResultKind::ClipboardItem)
                .cloned();
            let lookup_id = selected_row
                .as_ref()
                .map(|r| r.id.clone())
                .unwrap_or_else(|| path.clone());
            let resolved_text = self
                .clipboard
                .get_item(&lookup_id)
                .and_then(|item| {
                    item.text
                        .clone()
                        .or_else(|| item.file_path.clone())
                        .or_else(|| (!item.paths.is_empty()).then(|| item.paths.join("\n")))
                })
                .or_else(|| {
                    selected_row
                        .and_then(|r| r.path)
                        .filter(|p| !p.trim().is_empty())
                })
                .unwrap_or(path);
            if resolved_text.trim().is_empty() {
                effects.push(self.state_update_effect());
                effects.push(toast_error(self.t(
                    "该剪贴板条目没有可保存为短语的文本",
                    "Clipboard entry has no text to save as a snippet",
                )));
                return effects;
            }
            self.dismiss_transient_state();
            self.pending_snippet_prefill = Some(resolved_text);
            effects.extend([
                HostEffect::HideFloatingPreview,
                HostEffect::HidePanel,
                HostEffect::OpenSettingsWindow(Some("snippets".to_string())),
                self.state_update_effect(),
                self.settings_snapshot_effect(),
                HostEffect::RefreshSettingsProbes,
            ]);
            return effects;
        }
        if matches!(
            action_id.as_str(),
            "clipboard_toggle_pin" | "clipboard_delete" | "clipboard_clear"
        ) {
            let selected_clip_id = self
                .results
                .get(self.selected_index)
                .filter(|r| r.kind == ResultKind::ClipboardItem)
                .map(|r| r.id.clone())
                .or_else(|| (!path.trim().is_empty()).then(|| path.clone()));
            let mapped = match action_id.as_str() {
                "clipboard_toggle_pin" => {
                    self.handle_clipboard_action("toggle_pin", selected_clip_id)
                }
                "clipboard_delete" => self.handle_clipboard_action("delete", selected_clip_id),
                _ => self.handle_clipboard_action("clear_unpinned", None),
            };
            effects.extend(mapped);
            effects.push(HostEffect::ResizePanel);
            return effects;
        }
        if action_id == "run_as_admin"
            && let Some(row) = self.results.get(self.selected_index)
            && row.path.as_deref() == Some(path.as_str())
            && row.availability.as_deref() == Some("placeholder")
        {
            effects.push(self.state_update_effect());
            effects.push(toast_error(self.t(
                "云端占位文件不可直接以管理员运行",
                "Online-only cloud files cannot run as administrator",
            )));
            effects.push(HostEffect::ResizePanel);
            return effects;
        }
        if matches!(
            action_id.as_str(),
            "open" | "reveal" | "launch_app" | "run_as_admin" | "open_url" | "open_location"
        ) || action_id.starts_with("open_in_ai:")
        {
            self.record_frecency_key(&path);
        }
        if let Some(tool_id) = action_id.strip_prefix("open_in_ai:")
            && let Some(tool_name) = crate::ai_tools::desktop_tool_copies_path(tool_id)
            && let Some(dir) = crate::ai_tools::target_directory(Path::new(&path))
        {
            let dir_text = dir.to_string_lossy().into_owned();
            let toast = if self.is_zh() {
                format!("已复制目录路径并打开 {tool_name}")
            } else {
                format!("Copied folder path & opened {tool_name}")
            };
            effects.push(HostEffect::CopyText {
                text: dir_text,
                toast_message: Some(toast),
            });
        }
        if action_id == "paste_clipboard"
            && let Some(row) = self.results.get(self.selected_index)
            && row.kind == ResultKind::ClipboardItem
        {
            let outcome = Ok(ActionOutcome::PasteClipboard {
                id: row.id.clone(),
                text: row.path.clone().unwrap_or(path),
            });
            effects.extend(self.apply_action_outcome(outcome));
            return effects;
        }

        let action_effects = self.dispatch_action(&action_id, &path);
        let hiding = action_effects
            .iter()
            .any(|e| matches!(e, HostEffect::HidePanel));
        let has_state_update = action_effects
            .iter()
            .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::StateUpdate { .. })));
        effects.extend(action_effects);
        if !has_state_update {
            effects.push(self.state_update_effect());
        }
        if !hiding {
            effects.push(HostEffect::ResizePanel);
        }
        effects
    }

    fn handle_push_folder_scope(&mut self, path: String, name: String) -> Vec<HostEffect> {
        self.cancel_preview_hydration();
        self.cancel_preview_render();
        if self.scope_stack.last().map(|s| &s.path) != Some(&path) {
            self.scope_stack.push(ScopeBreadcrumb { path, name });
        }
        self.query.clear();
        self.selected_index = 0;
        self.overlay = OverlayState::None;
        self.context_items.clear();
        self.preview_state = PreviewUiState::Hidden;
        let search_gen = self.next_search_gen();
        self.refresh_results_with_options(true, true);
        let mut effects = vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
            state: PreviewUiState::Hidden,
        })];
        if let Some(async_effect) = self.build_schedule_async_search_effect(search_gen) {
            effects.push(async_effect);
        }
        effects.push(self.state_update_effect());
        effects.push(HostEffect::ResizePanel);
        effects
    }

    fn handle_pop_folder_scope(&mut self) -> Vec<HostEffect> {
        if self.scope_stack.pop().is_none() {
            return Vec::new();
        }
        self.cancel_preview_render();
        self.selected_index = 0;
        let search_gen = self.next_search_gen();
        self.refresh_results_with_options(true, true);
        let mut effects = Vec::new();
        if let Some(async_effect) = self.build_schedule_async_search_effect(search_gen) {
            effects.push(async_effect);
        }
        effects.push(self.state_update_effect());
        effects.push(HostEffect::ResizePanel);
        effects
    }

    fn handle_close_inline_preview(&mut self) -> Vec<HostEffect> {
        self.cancel_preview_hydration();
        self.cancel_preview_render();
        self.overlay = OverlayState::None;
        self.preview_state = PreviewUiState::Hidden;
        vec![
            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state: PreviewUiState::Hidden,
            }),
            self.state_update_effect(),
            HostEffect::ResizePanel,
        ]
    }

    fn handle_toggle_inline_preview(&mut self) -> Vec<HostEffect> {
        if matches!(self.overlay, OverlayState::InlinePreview { .. })
            || !matches!(self.preview_state, PreviewUiState::Hidden)
        {
            return self.handle_close_inline_preview();
        }

        let Some(path) = self.selected_preview_path() else {
            return Vec::new();
        };
        self.preview_sheet_index = 0;
        self.preview_pdf_page = 0;
        let mut effects = self.open_inline_preview_for_path(path, true);
        effects.push(self.state_update_effect());
        effects.push(HostEffect::ResizePanel);
        effects
    }

    fn handle_open_floating_preview(&mut self) -> Vec<HostEffect> {
        if self.floating_preview_open {
            self.floating_preview_open = false;
            self.floating_preview_state = PreviewUiState::Hidden;
            self.floating_preview_from_explorer = false;
            return vec![HostEffect::HideFloatingPreview];
        }
        let Some(path) = self.active_or_selected_preview_path() else {
            return Vec::new();
        };
        self.preview_sheet_index = 0;
        self.preview_pdf_page = 0;
        self.open_floating_preview_for_path(path, true)
    }

    fn open_floating_preview_for_path(
        &mut self,
        path: String,
        allow_cloud_download: bool,
    ) -> Vec<HostEffect> {
        self.open_floating_preview_with_options(path, allow_cloud_download, false)
    }

    fn open_floating_preview_with_options(
        &mut self,
        path: String,
        allow_cloud_download: bool,
        from_explorer: bool,
    ) -> Vec<HostEffect> {
        self.open_floating_preview_with_debounce(path, allow_cloud_download, from_explorer, 0)
    }

    fn open_floating_preview_with_debounce(
        &mut self,
        path: String,
        allow_cloud_download: bool,
        from_explorer: bool,
        debounce_ms: u64,
    ) -> Vec<HostEffect> {
        self.floating_preview_from_explorer = from_explorer;
        if let Some(reason) =
            unsupported_quicklook_preview_reason_localized(Path::new(&path), &self.locale)
        {
            self.cancel_preview_render();
            let state = PreviewUiState::Unavailable {
                path,
                reason: reason.clone(),
            };
            self.floating_preview_state = state.clone();
            if from_explorer {
                self.floating_preview_open = true;
                return vec![
                    HostEffect::ShowFloatingPreview(state),
                    self.floating_preview_update_effect(),
                ];
            }
            self.preview_state = state.clone();
            let mut effects = vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state,
            })];
            if self.floating_preview_open {
                effects.push(self.floating_preview_update_effect());
            }
            effects.push(toast_error(reason));
            return effects;
        }
        let generation = self.next_preview_render_gen();
        let loading = PreviewUiState::Loading { path: path.clone() };
        self.floating_preview_state = loading.clone();
        let query = (!from_explorer && !self.query.trim().is_empty())
            .then(|| self.query.trim().to_string());
        let mut effects = if from_explorer {
            self.floating_preview_open = true;
            vec![
                HostEffect::ShowFloatingPreview(loading),
                self.floating_preview_update_effect(),
            ]
        } else {
            self.preview_state = loading.clone();
            let mut list = vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state: loading,
            })];
            if self.floating_preview_open {
                list.push(self.floating_preview_update_effect());
            }
            list
        };
        effects.push(HostEffect::StartPreviewRender {
            generation,
            path,
            query,
            sheet_index: self.preview_sheet_index,
            page: self.preview_pdf_page,
            locale: self.locale.clone(),
            floating: true,
            allow_cloud_download,
            debounce_ms,
        });
        effects
    }

    fn handle_cancel_preview_hydration(&mut self) -> Vec<HostEffect> {
        self.cancel_preview_hydration();
        let toast_msg = self
            .t("已取消云端文件下载", "Cancelled cloud download")
            .to_string();
        if self.floating_preview_open
            && let PreviewUiState::Downloading {
                name,
                path,
                provider,
                ..
            } = &self.floating_preview_state
        {
            let state = PreviewUiState::Placeholder {
                name: name.clone(),
                path: path.clone(),
                provider: provider.clone(),
            };
            self.floating_preview_state = state.clone();
            if self.floating_preview_from_explorer {
                return vec![self.floating_preview_update_effect(), toast_info(toast_msg)];
            }
            self.preview_state = state.clone();
            return vec![
                HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                self.floating_preview_update_effect(),
                toast_info(toast_msg),
            ];
        }
        if let PreviewUiState::Downloading {
            name,
            path,
            provider,
            ..
        } = &self.preview_state
        {
            let state = PreviewUiState::Placeholder {
                name: name.clone(),
                path: path.clone(),
                provider: provider.clone(),
            };
            self.preview_state = state.clone();
            return vec![
                HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                toast_info(toast_msg),
            ];
        }
        Vec::new()
    }

    /// Processes a background `HydrationEvent` posted back to the UI thread.
    pub fn handle_preview_hydration_event(&mut self, msg: PreviewHydrationMsg) -> Vec<HostEffect> {
        if msg.generation != self.preview_hydration_gen {
            return Vec::new();
        }
        match msg.event {
            HydrationEvent::Progress(progress) => {
                let state = PreviewUiState::Downloading {
                    name: msg.name,
                    path: msg.path,
                    provider: msg.provider,
                    progress,
                };
                if msg.floating {
                    self.floating_preview_state = state.clone();
                    if self.floating_preview_from_explorer {
                        return vec![self.floating_preview_update_effect()];
                    }
                    self.preview_state = state.clone();
                    return vec![
                        HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                        self.floating_preview_update_effect(),
                    ];
                }
                self.preview_state = state.clone();
                vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                    state,
                })]
            }
            HydrationEvent::Completed => {
                let cmp = normalize_cmp_path(&msg.path);
                for row in &mut self.results {
                    if row
                        .path
                        .as_deref()
                        .is_some_and(|p| normalize_cmp_path(p) == cmp)
                    {
                        row.availability = Some("local".to_string());
                        if row.snippet.as_deref().is_some_and(|s| !s.is_empty()) {
                            row.has_preview = true;
                        }
                    }
                }
                if msg.floating {
                    if self.floating_preview_from_explorer {
                        self.open_floating_preview_with_options(msg.path, false, true)
                    } else {
                        let mut effects = self.open_floating_preview_for_path(msg.path, false);
                        effects.push(self.state_update_effect());
                        effects
                    }
                } else {
                    let mut effects = self.open_inline_preview_for_path(msg.path, false);
                    effects.push(self.state_update_effect());
                    effects.push(HostEffect::ResizePanel);
                    effects
                }
            }
            HydrationEvent::Cancelled => {
                let state = PreviewUiState::Placeholder {
                    name: msg.name,
                    path: msg.path,
                    provider: msg.provider,
                };
                if msg.floating {
                    self.floating_preview_state = state.clone();
                    if self.floating_preview_from_explorer {
                        return vec![self.floating_preview_update_effect()];
                    }
                    self.preview_state = state.clone();
                    return vec![
                        HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                        self.floating_preview_update_effect(),
                    ];
                }
                self.preview_state = state.clone();
                vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                    state,
                })]
            }
            HydrationEvent::Failed(reason) => {
                let state = PreviewUiState::Unavailable {
                    path: msg.path,
                    reason: reason.clone(),
                };
                if msg.floating {
                    self.floating_preview_state = state.clone();
                    if self.floating_preview_from_explorer {
                        return vec![
                            HostEffect::ShowFloatingPreview(state),
                            self.floating_preview_update_effect(),
                        ];
                    }
                    self.preview_state = state.clone();
                    return vec![
                        HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                        self.floating_preview_update_effect(),
                        toast_error(reason),
                    ];
                }
                self.preview_state = state.clone();
                vec![
                    HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                    toast_error(reason),
                ]
            }
        }
    }

    fn handle_preview_sheet_select(&mut self, index: usize) -> Vec<HostEffect> {
        self.preview_sheet_index = index;
        let Some(path) = self.active_or_selected_preview_path() else {
            return Vec::new();
        };
        let floating = self.floating_preview_open
            && !matches!(self.overlay, OverlayState::InlinePreview { .. });
        if let Some(reason) =
            unsupported_quicklook_preview_reason_localized(Path::new(&path), &self.locale)
        {
            let state = PreviewUiState::Unavailable {
                path,
                reason: reason.clone(),
            };
            if floating {
                self.floating_preview_state = state.clone();
                if self.floating_preview_from_explorer {
                    return vec![
                        HostEffect::ShowFloatingPreview(state),
                        self.floating_preview_update_effect(),
                    ];
                }
                self.preview_state = state.clone();
                return vec![
                    HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                    self.floating_preview_update_effect(),
                    toast_error(reason),
                ];
            }
            self.preview_state = state.clone();
            return vec![
                HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                toast_error(reason),
            ];
        }
        let generation = self.next_preview_render_gen();
        let loading = PreviewUiState::Loading { path: path.clone() };
        let query = (!self.floating_preview_from_explorer && !self.query.trim().is_empty())
            .then(|| self.query.trim().to_string());
        let mut effects = if floating {
            self.floating_preview_state = loading.clone();
            if self.floating_preview_from_explorer {
                vec![self.floating_preview_update_effect()]
            } else {
                self.preview_state = loading.clone();
                vec![
                    HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state: loading }),
                    self.floating_preview_update_effect(),
                ]
            }
        } else {
            self.preview_state = loading.clone();
            vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state: loading,
            })]
        };
        effects.push(HostEffect::StartPreviewRender {
            generation,
            path,
            query,
            sheet_index: index,
            page: self.preview_pdf_page,
            locale: self.locale.clone(),
            floating,
            allow_cloud_download: false,
            debounce_ms: 0,
        });
        effects
    }

    fn handle_preview_pdf_page(&mut self, page: usize) -> Vec<HostEffect> {
        let clamped_page = page.max(1);
        self.preview_pdf_page = clamped_page;
        let Some(path) = self.active_or_selected_preview_path() else {
            return Vec::new();
        };
        let floating = self.floating_preview_open
            && !matches!(self.overlay, OverlayState::InlinePreview { .. });
        if let Some(reason) =
            unsupported_quicklook_preview_reason_localized(Path::new(&path), &self.locale)
        {
            let state = PreviewUiState::Unavailable {
                path,
                reason: reason.clone(),
            };
            if floating {
                self.floating_preview_state = state.clone();
                if self.floating_preview_from_explorer {
                    return vec![
                        HostEffect::ShowFloatingPreview(state),
                        self.floating_preview_update_effect(),
                    ];
                }
                self.preview_state = state.clone();
                return vec![
                    HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                    self.floating_preview_update_effect(),
                    toast_error(reason),
                ];
            }
            self.preview_state = state.clone();
            return vec![
                HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                toast_error(reason),
            ];
        }
        let generation = self.next_preview_render_gen();
        let loading = PreviewUiState::Loading { path: path.clone() };
        let query = (!self.floating_preview_from_explorer && !self.query.trim().is_empty())
            .then(|| self.query.trim().to_string());
        let mut effects = if floating {
            self.floating_preview_state = loading.clone();
            if self.floating_preview_from_explorer {
                vec![self.floating_preview_update_effect()]
            } else {
                self.preview_state = loading.clone();
                vec![
                    HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state: loading }),
                    self.floating_preview_update_effect(),
                ]
            }
        } else {
            self.preview_state = loading.clone();
            vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state: loading,
            })]
        };
        effects.push(HostEffect::StartPreviewRender {
            generation,
            path,
            query,
            sheet_index: self.preview_sheet_index,
            page: clamped_page,
            locale: self.locale.clone(),
            floating,
            allow_cloud_download: false,
            debounce_ms: 0,
        });
        effects
    }

    /// Processes an asynchronous [`PreviewOutcome`] returned by the preview worker thread,
    /// dropping stale results whose `generation` no longer matches `self.preview_render_gen`.
    pub fn handle_preview_render_completed(
        &mut self,
        msg: PreviewRenderResultMsg,
    ) -> Vec<HostEffect> {
        if msg.generation != self.preview_render_gen.load(Ordering::Acquire) {
            return Vec::new();
        }
        match msg.outcome {
            PreviewOutcome::Ready(payload) => {
                self.preview_pdf_page = payload.current_page;
                let state = PreviewUiState::Ready(payload);
                if msg.floating {
                    self.floating_preview_open = true;
                    self.floating_preview_state = state.clone();
                    let floating_msg = self.floating_preview_update_effect();
                    let show = HostEffect::ShowFloatingPreview(state.clone());
                    if self.floating_preview_from_explorer {
                        vec![show, floating_msg]
                    } else if matches!(self.overlay, OverlayState::InlinePreview { .. }) {
                        self.preview_state = state.clone();
                        vec![
                            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                            show,
                            floating_msg,
                        ]
                    } else {
                        self.preview_state = PreviewUiState::Hidden;
                        vec![
                            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                                state: PreviewUiState::Hidden,
                            }),
                            show,
                            floating_msg,
                        ]
                    }
                } else {
                    self.overlay = OverlayState::InlinePreview { path: msg.path };
                    self.preview_state = state.clone();
                    vec![
                        HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                        self.state_update_effect(),
                        HostEffect::ResizePanel,
                    ]
                }
            }
            PreviewOutcome::Placeholder {
                name,
                path,
                provider,
            } => {
                if msg.allow_cloud_download {
                    let mut effects =
                        self.begin_preview_hydration(name, path, provider, msg.floating);
                    if !(msg.floating && self.floating_preview_from_explorer) {
                        effects.push(self.state_update_effect());
                        effects.push(HostEffect::ResizePanel);
                    }
                    effects
                } else {
                    let state = PreviewUiState::Placeholder {
                        name: name.clone(),
                        path: path.clone(),
                        provider: provider.clone(),
                    };
                    if !msg.floating {
                        self.preview_state = state.clone();
                        self.overlay = OverlayState::InlinePreview { path };
                        vec![
                            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                            self.state_update_effect(),
                            HostEffect::ResizePanel,
                        ]
                    } else {
                        self.floating_preview_state = state.clone();
                        if self.floating_preview_from_explorer {
                            self.floating_preview_open = true;
                            return vec![
                                HostEffect::ShowFloatingPreview(state),
                                self.floating_preview_update_effect(),
                            ];
                        }
                        self.preview_state = state.clone();
                        let msg_text = if self.is_zh() {
                            format!("{name}（{provider}）仅云端保存")
                        } else {
                            format!("{name} ({provider}) is cloud-only")
                        };
                        let mut effects =
                            vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                                state,
                            })];
                        if self.floating_preview_open {
                            effects.push(self.floating_preview_update_effect());
                        }
                        effects.push(toast_info(msg_text));
                        effects
                    }
                }
            }
            PreviewOutcome::Unavailable { path, reason } => {
                let state = PreviewUiState::Unavailable {
                    path: path.clone(),
                    reason: reason.clone(),
                };
                if msg.floating {
                    self.floating_preview_state = state.clone();
                    if self.floating_preview_from_explorer {
                        self.floating_preview_open = true;
                        return vec![
                            HostEffect::ShowFloatingPreview(state),
                            self.floating_preview_update_effect(),
                        ];
                    }
                    self.preview_state = state.clone();
                    let mut effects = vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                        state,
                    })];
                    if self.floating_preview_open {
                        effects.push(self.floating_preview_update_effect());
                    }
                    effects.push(toast_error(reason));
                    effects
                } else {
                    self.preview_state = state.clone();
                    self.overlay = OverlayState::InlinePreview { path };
                    vec![
                        HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                        self.state_update_effect(),
                        HostEffect::ResizePanel,
                    ]
                }
            }
        }
    }

    fn dispatch_action(&mut self, action_id: &str, path: &str) -> Vec<HostEffect> {
        self.apply_action_outcome(execute_action_localized(action_id, path, self.is_zh()))
    }

    fn apply_action_outcome(&mut self, outcome: Result<ActionOutcome>) -> Vec<HostEffect> {
        match outcome {
            Ok(ActionOutcome::NoOp) => Vec::new(),
            Ok(ActionOutcome::DismissPanel) => {
                self.dismiss_transient_state();
                vec![
                    HostEffect::HideFloatingPreview,
                    HostEffect::HidePanel,
                    self.state_update_effect(),
                ]
            }
            Ok(ActionOutcome::FillQuery(prefix)) => {
                self.query = prefix;
                self.selected_index = 0;
                self.overlay = OverlayState::None;
                self.context_items.clear();
                let search_gen = self.next_search_gen();
                self.refresh_results_with_options(true, true);
                let mut effects = Vec::new();
                if let Some(async_effect) = self.build_schedule_async_search_effect(search_gen) {
                    effects.push(async_effect);
                }
                effects.push(self.state_update_effect());
                effects.push(HostEffect::ResizePanel);
                effects
            }
            Ok(ActionOutcome::CopyText { text, toast }) => {
                self.mark_clipboard_consumed_or_stripped();
                vec![HostEffect::CopyText {
                    text,
                    toast_message: Some(toast),
                }]
            }
            Ok(ActionOutcome::DeferredShellAction { action_id, path }) => {
                self.dismiss_transient_state();
                vec![
                    HostEffect::HideFloatingPreview,
                    HostEffect::HidePanel,
                    self.state_update_effect(),
                    HostEffect::PerformShellAction { action_id, path },
                ]
            }
            Ok(ActionOutcome::Toast { message, is_error }) => {
                if !is_error && (message.starts_with("Copied:") || message.starts_with("已复制"))
                {
                    self.mark_clipboard_consumed_or_stripped();
                }
                vec![HostEffect::SendToUi(HostToUi::Toast { message, is_error })]
            }
            Ok(ActionOutcome::PushFolderScope { path, name }) => {
                self.handle_push_folder_scope(path, name)
            }
            Ok(ActionOutcome::OpenInlinePreview { path }) => {
                let mut effects = self.open_inline_preview_for_path(path, true);
                effects.push(self.state_update_effect());
                effects.push(HostEffect::ResizePanel);
                effects
            }
            Ok(ActionOutcome::OpenSettings(tab)) => {
                self.dismiss_transient_state();
                vec![
                    HostEffect::HideFloatingPreview,
                    HostEffect::HidePanel,
                    HostEffect::OpenSettingsWindow(tab),
                ]
            }
            Ok(ActionOutcome::ActivateSnippet(id)) => self.activate_snippet_by_id(&id),
            Ok(ActionOutcome::PasteClipboard { id, text }) => {
                if let Some(item) = self.clipboard.get_item(&id).cloned() {
                    self.mark_clipboard_consumed_or_stripped();
                    let target_hwnd = self.last_foreground_hwnd;
                    self.dismiss_transient_state();
                    return vec![
                        HostEffect::PasteClipboardItem { item, target_hwnd },
                        HostEffect::HideFloatingPreview,
                        HostEffect::HidePanel,
                    ];
                }
                let resolved = if !text.trim().is_empty() {
                    text
                } else {
                    self.clipboard.get_text(&id).unwrap_or_default().to_string()
                };
                if resolved.is_empty() {
                    return vec![toast_error(self.t(
                        "该剪贴板条目没有可粘贴的内容",
                        "Clipboard entry has no text to paste",
                    ))];
                }
                self.mark_clipboard_consumed_or_stripped();
                let target_hwnd = self.last_foreground_hwnd;
                self.dismiss_transient_state();
                vec![
                    HostEffect::PasteText {
                        text: resolved,
                        target_hwnd,
                    },
                    HostEffect::HideFloatingPreview,
                    HostEffect::HidePanel,
                ]
            }
            Ok(ActionOutcome::RunWindowCommand(cmd_id)) => {
                let target_hwnd = self.last_foreground_hwnd;
                self.dismiss_transient_state();
                vec![
                    HostEffect::HideFloatingPreview,
                    HostEffect::HidePanel,
                    HostEffect::ExecuteWindowCommand {
                        cmd_id,
                        target_hwnd,
                    },
                ]
            }
            Ok(ActionOutcome::RunScript(id)) => self.handle_run_script(&id),
            Ok(ActionOutcome::RunAi {
                mode,
                text,
                target_lang,
            }) => self.handle_run_ai_prompt(mode, text, target_lang),
            Ok(ActionOutcome::OpenUrl(url)) => {
                self.dismiss_transient_state();
                vec![
                    HostEffect::HideFloatingPreview,
                    HostEffect::HidePanel,
                    HostEffect::OpenUrl(url),
                ]
            }
            Ok(ActionOutcome::EmptyRecycleBin) => {
                self.dismiss_transient_state();
                vec![
                    HostEffect::HideFloatingPreview,
                    HostEffect::HidePanel,
                    HostEffect::EmptyRecycleBin,
                ]
            }
            Err(err) => vec![toast_error(err.to_string())],
        }
    }

    fn execute_quick_switch_target(
        &mut self,
        dialog: DialogContext,
        path: &str,
        is_dir: bool,
    ) -> Vec<HostEffect> {
        self.dismiss_transient_state();
        vec![
            HostEffect::HideFloatingPreview,
            HostEffect::ExecuteQuickSwitch {
                dialog,
                path: PathBuf::from(path),
                is_dir,
            },
            HostEffect::HidePanel,
        ]
    }

    fn handle_open_citation_preview(
        &mut self,
        path: String,
        query: String,
        pdf_page: Option<u32>,
    ) -> Vec<HostEffect> {
        if Path::new(&path).is_dir() {
            return vec![HostEffect::PerformShellAction {
                action_id: "open".to_string(),
                path,
            }];
        }
        self.preview_sheet_index = 0;
        self.preview_pdf_page = pdf_page.map(|p| p.max(1) as usize).unwrap_or(0);
        if let Some(reason) =
            unsupported_quicklook_preview_reason_localized(Path::new(&path), &self.locale)
        {
            self.cancel_preview_render();
            let state = PreviewUiState::Unavailable {
                path: path.clone(),
                reason,
            };
            self.overlay = OverlayState::InlinePreview { path };
            self.preview_state = state.clone();
            return vec![
                HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                self.state_update_effect(),
                HostEffect::ResizePanel,
            ];
        }
        let generation = self.next_preview_render_gen();
        let loading = PreviewUiState::Loading { path: path.clone() };
        self.overlay = OverlayState::InlinePreview { path: path.clone() };
        self.preview_state = loading.clone();
        let query_opt = (!query.trim().is_empty()).then(|| query.trim().to_string());
        vec![
            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state: loading }),
            HostEffect::StartPreviewRender {
                generation,
                path,
                query: query_opt,
                sheet_index: 0,
                page: self.preview_pdf_page,
                locale: self.locale.clone(),
                floating: false,
                allow_cloud_download: false,
                debounce_ms: 0,
            },
            self.state_update_effect(),
            HostEffect::ResizePanel,
        ]
    }

    fn open_inline_preview_for_path(
        &mut self,
        path: String,
        allow_cloud_download: bool,
    ) -> Vec<HostEffect> {
        self.open_inline_preview_with_debounce(path, allow_cloud_download, 0)
    }

    fn open_inline_preview_with_debounce(
        &mut self,
        path: String,
        allow_cloud_download: bool,
        debounce_ms: u64,
    ) -> Vec<HostEffect> {
        if let Some(reason) =
            unsupported_quicklook_preview_reason_localized(Path::new(&path), &self.locale)
        {
            self.cancel_preview_render();
            let state = PreviewUiState::Unavailable {
                path: path.clone(),
                reason,
            };
            self.overlay = OverlayState::InlinePreview { path };
            self.preview_state = state.clone();
            return vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state,
            })];
        }
        let generation = self.next_preview_render_gen();
        let loading = PreviewUiState::Loading { path: path.clone() };
        self.overlay = OverlayState::InlinePreview { path: path.clone() };
        self.preview_state = loading.clone();
        let query = (!self.query.trim().is_empty()).then(|| self.query.trim().to_string());
        vec![
            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state: loading }),
            HostEffect::StartPreviewRender {
                generation,
                path,
                query,
                sheet_index: self.preview_sheet_index,
                page: self.preview_pdf_page,
                locale: self.locale.clone(),
                floating: false,
                allow_cloud_download,
                debounce_ms,
            },
        ]
    }

    fn begin_preview_hydration(
        &mut self,
        name: String,
        path: String,
        provider: String,
        floating: bool,
    ) -> Vec<HostEffect> {
        self.cancel_preview_hydration();
        let generation = self.preview_hydration_gen;
        let cancel = Arc::new(AtomicBool::new(false));
        self.preview_hydration_cancel = Arc::clone(&cancel);

        let downloading = PreviewUiState::Downloading {
            name: name.clone(),
            path: path.clone(),
            provider: provider.clone(),
            progress: Some(0),
        };
        let mut effects = if floating {
            self.floating_preview_state = downloading.clone();
            if self.floating_preview_from_explorer {
                self.floating_preview_open = true;
                vec![
                    HostEffect::ShowFloatingPreview(downloading),
                    self.floating_preview_update_effect(),
                ]
            } else {
                self.preview_state = downloading.clone();
                let mut list = vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                    state: downloading,
                })];
                if self.floating_preview_open {
                    list.push(self.floating_preview_update_effect());
                }
                list
            }
        } else {
            self.overlay = OverlayState::InlinePreview { path: path.clone() };
            self.preview_state = downloading.clone();
            vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state: downloading,
            })]
        };

        effects.push(HostEffect::StartPreviewHydration {
            generation,
            path,
            name,
            provider,
            floating,
            cancel,
        });
        effects
    }

    fn refresh_inline_preview_for_selection(&mut self) -> Vec<HostEffect> {
        self.cancel_preview_hydration();
        let Some(path) = self.selected_preview_path() else {
            self.cancel_preview_render();
            self.overlay = OverlayState::None;
            self.preview_state = PreviewUiState::Hidden;
            return vec![
                HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                    state: PreviewUiState::Hidden,
                }),
                self.state_update_effect(),
                HostEffect::ResizePanel,
            ];
        };
        self.preview_sheet_index = 0;
        self.preview_pdf_page = 0;
        self.open_inline_preview_with_debounce(path, false, 75)
    }

    fn clipboard_item_preview_path(&self, row: &ResultRow) -> Option<String> {
        let item = self.clipboard.get_item(&row.id)?;
        if item.kind == "image" {
            item.file_path.clone()
        } else if item.kind == "files" {
            item.paths
                .first()
                .cloned()
                .or_else(|| item.file_path.clone())
        } else {
            None
        }
    }

    fn selected_preview_path(&self) -> Option<String> {
        self.results
            .get(self.selected_index)
            .and_then(|row| match row.kind {
                ResultKind::File | ResultKind::QuickSwitchFolder => row.path.clone(),
                ResultKind::ClipboardItem => self.clipboard_item_preview_path(row),
                _ => None,
            })
    }

    fn active_or_selected_preview_path(&self) -> Option<String> {
        match &self.overlay {
            OverlayState::InlinePreview { path } => Some(path.clone()),
            _ if self.floating_preview_from_explorer && self.floating_preview_open => {
                self.floating_preview_path()
            }
            _ => self.selected_preview_path().or_else(|| {
                self.floating_preview_open
                    .then(|| self.floating_preview_path())
                    .flatten()
            }),
        }
    }

    pub fn refresh_results(&mut self) {
        self.refresh_results_with_options(false, false);
    }

    fn refresh_results_with_options(&mut self, cached_icons_only: bool, fast_lane_only: bool) {
        let state = QueryState {
            query: self.query.clone(),
            scope_stack: self.scope_stack.clone(),
            mode: self.mode.clone(),
        };
        let services = SearchServices {
            engine: &self.engine,
            apps: &self.apps,
            file_icons: &self.file_icons,
            settings: &self.settings,
            currency_rates: self.currency_store.snapshot(),
            snippets: &self.snippets,
            clipboard: &self.clipboard,
            bookmarks: &self.bookmarks,
            scripts: &self.scripts,
            captured_context: self.captured_context.as_ref(),
            resolved_locale: Some(self.locale.as_str()),
        };
        let mut rows = evaluate_search_with_options(
            &state,
            &services,
            SearchEvalOptions {
                cached_icons_only,
                fast_lane_only,
                include_semantic: false,
                frecency: Some(&self.frecency),
                now_ms: current_unix_ms(),
            },
        );

        if self.settings.show_recent_files
            && self.active_dialog.is_none()
            && self.query.trim().is_empty()
            && self.scope_stack.is_empty()
        {
            for hit in self.engine.recent_files(5) {
                if rows
                    .iter()
                    .any(|r| r.path.as_deref() == Some(hit.path.as_str()))
                {
                    continue;
                }
                let icon_data_uri = if cached_icons_only {
                    self.file_icons
                        .cached_icon_for_path(&hit.path, false, false)
                } else {
                    self.file_icons.icon_for_path(&hit.path, false, false)
                };
                rows.push(ResultRow {
                    id: format!("recent:{}", hit.path),
                    title: hit.name.clone(),
                    subtitle: hit.path.clone(),
                    path: Some(hit.path.clone()),
                    kind: ResultKind::File,
                    availability: Some(hit.availability.clone()),
                    category_badge: Some(
                        crate::i18n::t(&self.locale, "search.recent_section").to_string(),
                    ),
                    icon_data_uri,
                    symbol: Some("doc".to_string()),
                    snippet: None,
                    has_preview: true,
                    highlight_ranges: Vec::new(),
                });
            }
        }

        if self.active_dialog.is_some()
            && self.query.trim().is_empty()
            && self.scope_stack.is_empty()
            && !self.quick_switch_folders.is_empty()
        {
            let mut merged = Vec::new();
            for folder in &self.quick_switch_folders {
                let already_present = rows
                    .iter()
                    .any(|r| r.path.as_deref() == Some(folder.path.as_str()));
                if !already_present {
                    let icon_data_uri = if cached_icons_only {
                        self.file_icons
                            .cached_icon_for_path(&folder.path, true, false)
                    } else {
                        self.file_icons.icon_for_path(&folder.path, true, false)
                    };
                    merged.push(ResultRow {
                        id: format!("qs:{}", folder.path),
                        title: folder.name.clone(),
                        subtitle: folder.path.clone(),
                        path: Some(folder.path.clone()),
                        kind: ResultKind::QuickSwitchFolder,
                        availability: Some("local".to_string()),
                        category_badge: Some(if folder.pinned {
                            if self.is_zh() {
                                "置顶目录"
                            } else {
                                "Pinned"
                            }
                            .to_string()
                        } else {
                            if self.is_zh() {
                                "当前窗口"
                            } else {
                                "Explorer"
                            }
                            .to_string()
                        }),
                        icon_data_uri,
                        symbol: Some("folder".to_string()),
                        snippet: None,
                        has_preview: false,
                        highlight_ranges: Vec::new(),
                    });
                }
            }
            merged.extend(rows);
            rows = merged;
        }

        self.results = rows;
        if self.results.is_empty() {
            self.selected_index = 0;
        } else if self.selected_index >= self.results.len() {
            self.selected_index = self.results.len() - 1;
        }
    }

    fn apply_migration_from_path(&mut self, path: &Path) -> Vec<HostEffect> {
        let mut bundle = match lumen::migrate::import_auto(path) {
            Ok(b) => b,
            Err(err) => {
                let msg = crate::i18n::t_fmt(
                    &self.locale,
                    "migration.error_invalid",
                    &[("reason", &err.to_string())],
                );
                return vec![toast_error(msg)];
            }
        };
        let _ = bundle.dedupe();
        let mut imported_snips = 0usize;
        let mut imported_quicklinks = 0usize;
        let mut imported_aliases = 0usize;
        let mut imported_scripts = 0usize;
        let mut skipped = 0usize;

        for snip in &bundle.snippets {
            let alias = if snip.keyword.trim().is_empty() {
                let cleaned: String = snip
                    .title
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .take(16)
                    .collect::<String>()
                    .to_ascii_lowercase();
                if cleaned.is_empty() {
                    format!("snip{}", imported_snips + 1)
                } else {
                    cleaned
                }
            } else {
                snip.keyword.trim().to_string()
            };
            if self
                .snippets
                .upsert(None, &snip.title, &alias, &snip.content, snip.pinned)
                .is_ok()
            {
                imported_snips += 1;
            } else {
                skipped += 1;
            }
        }

        for folder in &bundle.folder_aliases {
            let alias = folder.alias.trim().to_ascii_lowercase();
            let p = PathBuf::from(&folder.path);
            if !alias.is_empty() && !self.settings.folder_aliases.contains_key(&alias) && p.exists()
            {
                self.settings.folder_aliases.insert(alias, p);
                imported_aliases += 1;
            } else {
                skipped += 1;
            }
        }

        if !bundle.scripts.is_empty()
            && let Some(scripts_dir) = self.settings.scripts_folder.as_ref()
            && scripts_dir.is_dir()
        {
            for sc in &bundle.scripts {
                let target = scripts_dir.join(&sc.filename);
                if target.exists() {
                    skipped += 1;
                    continue;
                }
                if std::fs::write(&target, &sc.content).is_ok() {
                    imported_scripts += 1;
                } else {
                    skipped += 1;
                }
            }
        } else {
            skipped += bundle.scripts.len();
        }

        for ql in &bundle.quicklinks {
            let Some(keyword) = normalize_quicklink_keyword(&ql.keyword) else {
                skipped += 1;
                continue;
            };
            let Ok(url_template) = validate_quicklink_url_template(&ql.url_template) else {
                skipped += 1;
                continue;
            };
            let duplicate = self.settings.custom_quicklinks.iter().any(|existing| {
                existing.keyword.eq_ignore_ascii_case(&keyword)
                    || existing.url_template == url_template
            });
            if duplicate {
                skipped += 1;
                continue;
            }
            if self
                .settings
                .upsert_custom_quicklink(None, &ql.name, &keyword, &url_template, false)
                .is_ok()
            {
                imported_quicklinks += 1;
            } else {
                skipped += 1;
            }
        }

        let mut effects = self.persist_settings();
        self.refresh_results();
        effects.push(self.state_update_effect());
        effects.push(self.settings_snapshot_effect());
        let summary = crate::i18n::t_fmt(
            &self.locale,
            "migration.summary",
            &[
                ("snippets", &imported_snips.to_string()),
                ("quicklinks", &imported_quicklinks.to_string()),
                ("aliases", &imported_aliases.to_string()),
                ("scripts", &imported_scripts.to_string()),
                ("skipped", &skipped.to_string()),
            ],
        );
        effects.push(toast_info(summary));
        effects
    }

    fn export_config_bundle_to_path(&self, target: &Path) -> Vec<HostEffect> {
        let out_path = if target.is_dir() {
            target.join("lumen-config-bundle.json")
        } else {
            target.to_path_buf()
        };
        let bundle = lumen::migrate::LumenConfigBundle {
            schema_version: lumen::migrate::BUNDLE_SCHEMA_VERSION,
            source: "lumen-windows".to_string(),
            snippets: self
                .snippets
                .all_views()
                .into_iter()
                .map(|s| lumen::migrate::MigratedSnippet {
                    title: s.title,
                    keyword: s.alias,
                    content: s.content,
                    pinned: s.pinned_to_home,
                })
                .collect(),
            quicklinks: self
                .settings
                .custom_quicklinks
                .iter()
                .map(|q| lumen::migrate::MigratedQuicklink {
                    name: q.name.clone(),
                    keyword: q.keyword.clone(),
                    url_template: q.url_template.clone(),
                })
                .collect(),
            folder_aliases: self
                .settings
                .folder_aliases
                .iter()
                .map(|(alias, p)| lumen::migrate::MigratedFolderAlias {
                    alias: alias.clone(),
                    path: p.to_string_lossy().into_owned(),
                })
                .collect(),
            scripts: Vec::new(),
            warnings: Vec::new(),
        };
        match bundle
            .to_pretty_json()
            .and_then(|json| crate::security::write_private_atomic(&out_path, json.as_bytes()))
        {
            Ok(()) => {
                let path_str = out_path.to_string_lossy().into_owned();
                let msg = crate::i18n::t_fmt(
                    &self.locale,
                    "migration.export_success",
                    &[("path", &path_str)],
                );
                vec![toast_info(msg)]
            }
            Err(err) => {
                let msg = crate::i18n::t_fmt(
                    &self.locale,
                    "migration.error_invalid",
                    &[("reason", &err.to_string())],
                );
                vec![toast_error(msg)]
            }
        }
    }

    fn persist_settings(&self) -> Vec<HostEffect> {
        if let Err(err) = self.settings.save(&self.settings_path) {
            vec![toast_error(if self.is_zh() {
                format!("保存设置失败：{err}")
            } else {
                format!("Failed to save settings: {err}")
            })]
        } else {
            Vec::new()
        }
    }

    fn handle_start_file_drag(&self, index: usize) -> Vec<HostEffect> {
        let Some(row) = self.results.get(index) else {
            return Vec::new();
        };
        if row.kind != ResultKind::File {
            return Vec::new();
        }
        if row.availability.as_deref() == Some("placeholder") {
            return vec![toast_error(
                crate::i18n::t(self.locale(), "quicklinks.drag_cannot_cloud").to_string(),
            )];
        }
        let Some(raw_path) = row.path.as_deref().map(str::trim).filter(|p| !p.is_empty()) else {
            return Vec::new();
        };
        match crate::drag_drop::validate_draggable_local_file(Path::new(raw_path)) {
            Ok(clean_path) => vec![HostEffect::StartFileDrag { path: clean_path }],
            Err(err) => vec![toast_error(err.to_string())],
        }
    }

    fn handle_save_custom_quicklink(
        &mut self,
        id: Option<String>,
        name: String,
        keyword: String,
        url_template: String,
        pinned: bool,
    ) -> Vec<HostEffect> {
        match self.settings.upsert_custom_quicklink(
            id.as_deref(),
            &name,
            &keyword,
            &url_template,
            pinned,
        ) {
            Ok(saved) => {
                let mut effects = self.persist_settings();
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(crate::i18n::t_fmt(
                    self.locale(),
                    "quicklinks.saved_toast",
                    &[("keyword", &saved.keyword)],
                )));
                effects
            }
            Err(err) => vec![
                self.settings_snapshot_effect(),
                toast_error(err.to_string()),
            ],
        }
    }

    fn handle_delete_custom_quicklink(&mut self, id: &str) -> Vec<HostEffect> {
        if self.settings.delete_custom_quicklink(id) {
            let mut effects = self.persist_settings();
            self.refresh_results();
            effects.push(self.state_update_effect());
            effects.push(self.settings_snapshot_effect());
            effects.push(toast_info(
                crate::i18n::t(self.locale(), "quicklinks.deleted_toast").to_string(),
            ));
            effects
        } else {
            vec![toast_error(
                crate::i18n::t(self.locale(), "quicklinks.not_found").to_string(),
            )]
        }
    }

    fn handle_toggle_custom_quicklink_pin(&mut self, id: &str) -> Vec<HostEffect> {
        match self.settings.toggle_custom_quicklink_pin(id) {
            Some(pinned) => {
                let mut effects = self.persist_settings();
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                let key = if pinned {
                    "quicklinks.pinned_toast"
                } else {
                    "quicklinks.unpinned_toast"
                };
                effects.push(toast_info(crate::i18n::t(self.locale(), key).to_string()));
                effects
            }
            None => vec![toast_error(
                crate::i18n::t(self.locale(), "quicklinks.not_found").to_string(),
            )],
        }
    }

    fn handle_unpin_app(&mut self, path: &str) -> Vec<HostEffect> {
        if self.settings.unpin_app(Path::new(path)) {
            let mut effects = self.persist_settings();
            self.refresh_results();
            effects.push(self.state_update_effect());
            effects.push(self.settings_snapshot_effect());
            effects.push(toast_info(
                crate::i18n::t(self.locale(), "apps.unpinned_toast").to_string(),
            ));
            effects
        } else {
            Vec::new()
        }
    }

    fn dismiss_transient_state(&mut self) {
        self.cancel_preview_hydration();
        self.cancel_preview_render();
        self.cancel_ai_prompt();
        self.next_search_gen();
        self.query.clear();
        self.scope_stack.clear();
        self.mode = None;
        self.selected_index = 0;
        self.results.clear();
        self.captured_context = None;
        self.overlay = OverlayState::None;
        self.context_items.clear();
        self.preview_state = PreviewUiState::Hidden;
        self.floating_preview_open = false;
        self.floating_preview_state = PreviewUiState::Hidden;
        self.floating_preview_from_explorer = false;
        self.ai_card_open = false;
        self.script_card_open = false;
        self.ime_composing = false;
        self.active_dialog = None;
        self.quick_switch_folders.clear();
    }

    fn activate_snippet_by_id(&mut self, id: &str) -> Vec<HostEffect> {
        let Some(snippet) = self.snippets.get(id).cloned() else {
            return vec![toast_error(self.t("未找到该短语", "Snippet not found"))];
        };
        let safe_clip = read_safe_clipboard_for_snippet();
        let expanded = expand_template_now(&snippet.content, safe_clip.as_deref());
        let _ = self.snippets.note_used(id);
        let target_hwnd = self.last_foreground_hwnd;
        self.dismiss_transient_state();
        vec![
            HostEffect::PasteText {
                text: expanded,
                target_hwnd,
            },
            HostEffect::HideFloatingPreview,
            HostEffect::HidePanel,
            self.state_update_effect(),
            self.settings_snapshot_effect(),
        ]
    }

    fn handle_clipboard_action(&mut self, action: &str, id: Option<String>) -> Vec<HostEffect> {
        match action.trim() {
            "paste" => {
                let Some(target_id) = id else {
                    return vec![toast_error(
                        self.t("缺少剪贴板条目 ID", "Missing clipboard item ID"),
                    )];
                };
                if let Some(item) = self
                    .clipboard
                    .get_item(&target_id)
                    .filter(|i| i.kind != "text")
                    .cloned()
                {
                    self.mark_clipboard_consumed_or_stripped();
                    let target_hwnd = self.last_foreground_hwnd;
                    self.dismiss_transient_state();
                    return vec![
                        HostEffect::PasteClipboardItem { item, target_hwnd },
                        HostEffect::HideFloatingPreview,
                        HostEffect::HidePanel,
                        self.state_update_effect(),
                        self.settings_snapshot_effect(),
                    ];
                }
                let Some(text) = self.clipboard.get_text(&target_id).map(str::to_string) else {
                    return vec![toast_error(
                        self.t("该剪贴板条目已不存在", "Clipboard entry no longer exists"),
                    )];
                };
                self.mark_clipboard_consumed_or_stripped();
                let target_hwnd = self.last_foreground_hwnd;
                self.dismiss_transient_state();
                vec![
                    HostEffect::PasteText { text, target_hwnd },
                    HostEffect::HideFloatingPreview,
                    HostEffect::HidePanel,
                    self.state_update_effect(),
                    self.settings_snapshot_effect(),
                ]
            }
            "copy" => {
                let Some(target_id) = id else {
                    return vec![toast_error(
                        self.t("缺少剪贴板条目 ID", "Missing clipboard item ID"),
                    )];
                };
                let toast_msg = self
                    .t("已复制到剪贴板", "Copied clipboard entry")
                    .to_string();
                if let Some(item) = self
                    .clipboard
                    .get_item(&target_id)
                    .filter(|i| i.kind != "text")
                    .cloned()
                {
                    self.mark_clipboard_consumed_or_stripped();
                    return vec![HostEffect::CopyClipboardItem {
                        item,
                        toast_message: Some(toast_msg),
                    }];
                }
                let Some(text) = self.clipboard.get_text(&target_id).map(str::to_string) else {
                    return vec![toast_error(
                        self.t("该剪贴板条目已不存在", "Clipboard entry no longer exists"),
                    )];
                };
                self.mark_clipboard_consumed_or_stripped();
                vec![HostEffect::CopyText {
                    text,
                    toast_message: Some(toast_msg),
                }]
            }
            "pin" | "unpin" | "toggle_pin" => {
                let Some(target_id) = id else {
                    return vec![toast_error(
                        self.t("缺少剪贴板条目 ID", "Missing clipboard item ID"),
                    )];
                };
                let found = if action == "toggle_pin" {
                    self.clipboard.toggle_pin(&target_id).is_some()
                } else {
                    let desired = action == "pin";
                    if let Some(item) = self.clipboard.items.iter_mut().find(|i| i.id == target_id)
                    {
                        item.pinned = desired;
                        true
                    } else {
                        false
                    }
                };
                if !found {
                    return vec![toast_error(
                        self.t("未找到该剪贴板条目", "Clipboard entry not found"),
                    )];
                }
                if let Err(err) = self.clipboard.save() {
                    return vec![toast_error(if self.is_zh() {
                        format!("保存剪贴板历史失败：{err}")
                    } else {
                        format!("Failed to save clipboard: {err}")
                    })];
                }
                self.refresh_results();
                vec![self.state_update_effect(), self.settings_snapshot_effect()]
            }
            "delete" => {
                let Some(target_id) = id else {
                    return vec![toast_error(
                        self.t("缺少剪贴板条目 ID", "Missing clipboard item ID"),
                    )];
                };
                if !self.clipboard.delete(&target_id) {
                    return Vec::new();
                }
                if let Err(err) = self.clipboard.save() {
                    return vec![toast_error(if self.is_zh() {
                        format!("保存剪贴板历史失败：{err}")
                    } else {
                        format!("Failed to save clipboard: {err}")
                    })];
                }
                self.refresh_results();
                vec![self.state_update_effect(), self.settings_snapshot_effect()]
            }
            "clear_all" => {
                self.clipboard.clear_all();
                self.mark_clipboard_consumed_or_stripped();
                if matches!(
                    self.captured_context,
                    Some(CapturedContext::ClipboardText { .. })
                ) {
                    self.captured_context = None;
                }
                if let Err(err) = self.clipboard.save() {
                    return vec![toast_error(if self.is_zh() {
                        format!("保存剪贴板历史失败：{err}")
                    } else {
                        format!("Failed to save clipboard: {err}")
                    })];
                }
                self.refresh_results();
                vec![
                    self.state_update_effect(),
                    self.settings_snapshot_effect(),
                    toast_info(self.t("已清空剪贴板历史", "Cleared clipboard history")),
                ]
            }
            "clear" | "clear_unpinned" => {
                self.clipboard.clear_unpinned();
                if let Err(err) = self.clipboard.save() {
                    return vec![toast_error(if self.is_zh() {
                        format!("保存剪贴板历史失败：{err}")
                    } else {
                        format!("Failed to save clipboard: {err}")
                    })];
                }
                self.refresh_results();
                vec![
                    self.state_update_effect(),
                    self.settings_snapshot_effect(),
                    toast_info(self.t(
                        "已清空未置顶的剪贴板条目",
                        "Cleared unpinned clipboard entries",
                    )),
                ]
            }
            other => vec![toast_error(if self.is_zh() {
                format!("不支持的剪贴板操作：{other}")
            } else {
                format!("Unsupported clipboard action: {other}")
            })],
        }
    }

    fn handle_volume_action(&mut self, action: &str, path: &str) -> Vec<HostEffect> {
        match action.trim() {
            "index" => vec![HostEffect::IndexExternalVolume(PathBuf::from(path))],
            "forget" => match self.engine.forget_external_volume(Path::new(path)) {
                Ok(()) => {
                    self.cached_external_volumes = None;
                    self.refresh_results();
                    vec![
                        self.state_update_effect(),
                        self.settings_snapshot_effect(),
                        toast_info(self.t("已移除卷索引", "Removed volume index")),
                    ]
                }
                Err(err) => vec![toast_error(err.to_string())],
            },
            other => vec![toast_error(if self.is_zh() {
                format!("不支持的卷操作：{other}")
            } else {
                format!("Unsupported volume action: {other}")
            })],
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_save_ai_provider(
        &mut self,
        id: Option<String>,
        name: String,
        base_url: String,
        model: String,
        api_format: Option<String>,
        api_key: Option<String>,
        clear_api_key: bool,
        set_active: bool,
    ) -> Vec<HostEffect> {
        if name.trim().is_empty() || base_url.trim().is_empty() {
            return vec![toast_error(self.t(
                "请填写服务商名称和 API Base URL",
                "Provider name and API base URL are required",
            ))];
        }
        if let Err(err) = validate_endpoint(&base_url) {
            return vec![toast_error(err.to_string())];
        }
        let saved = self.settings.upsert_ai_provider(
            id.as_deref(),
            &name,
            &base_url,
            &model,
            api_format.as_deref(),
            set_active,
        );
        let secret_key = ai_provider_secret_key(&saved.id);
        if clear_api_key {
            if let Err(err) = self.secrets.remove_secret(&secret_key) {
                return vec![toast_error(if self.is_zh() {
                    format!("清除 API 密钥失败：{err}")
                } else {
                    format!("Failed to clear API key: {err}")
                })];
            }
        } else if let Some(key_val) = api_key.as_deref().map(str::trim).filter(|s| !s.is_empty())
            && let Err(err) = self.secrets.set_secret(&secret_key, key_val)
        {
            return vec![toast_error(if self.is_zh() {
                format!("加密保存 API 密钥失败：{err}")
            } else {
                format!("Failed to encrypt API key: {err}")
            })];
        }

        let mut effects = self.persist_settings();
        effects.push(self.settings_snapshot_effect());
        effects.push(toast_info(if self.is_zh() {
            format!("已保存 AI 服务商 '{}'", saved.name)
        } else {
            format!("Saved AI provider '{}'", saved.name)
        }));
        effects
    }

    fn handle_test_ai_provider(&self, id: &str) -> Vec<HostEffect> {
        let Some(provider) = self
            .settings
            .ai_providers
            .iter()
            .find(|p| p.id == id)
            .cloned()
        else {
            return vec![toast_error(
                self.t("未找到该 AI 服务商", "AI provider not found"),
            )];
        };
        let api_key = match self
            .secrets
            .get_secret(&ai_provider_secret_key(&provider.id))
        {
            Ok(k) => k,
            Err(err) => {
                return vec![toast_error(if self.is_zh() {
                    format!("读取 API 密钥失败：{err}")
                } else {
                    format!("Failed to read API key: {err}")
                })];
            }
        };
        vec![HostEffect::TestAiProvider {
            provider_name: provider.name,
            base_url: provider.base_url,
            model: provider.model,
            api_key,
        }]
    }

    fn find_secret_for_base_url(&self, base_url: &str) -> Option<String> {
        let normalized = base_url.trim().trim_end_matches('/');
        let prov = self
            .settings
            .ai_providers
            .iter()
            .find(|p| p.base_url.eq_ignore_ascii_case(normalized))?;
        self.secrets
            .get_secret(&ai_provider_secret_key(&prov.id))
            .ok()
            .flatten()
    }

    fn handle_run_ai_prompt(
        &mut self,
        mode: String,
        text: String,
        target_lang: Option<String>,
    ) -> Vec<HostEffect> {
        let is_tr = matches!(
            mode.trim().to_ascii_lowercase().as_str(),
            "translate" | "translation" | "tr"
        );
        let trimmed = text.trim();
        let resolved_text = if !trimmed.is_empty() {
            if !is_tr
                && let Some(CapturedContext::SelectedText { text: sel, .. }) =
                    self.captured_context.as_ref()
            {
                let sel_trimmed = sel.trim();
                if !sel_trimmed.is_empty()
                    && trimmed != sel_trimmed
                    && !trimmed.contains("\n\n---\n")
                {
                    format!("{trimmed}\n\n---\n{sel_trimmed}")
                } else {
                    text
                }
            } else {
                text
            }
        } else if let Some(ctx_text) = self
            .captured_context
            .as_ref()
            .and_then(|c| c.text_payload())
        {
            ctx_text.to_string()
        } else if !is_tr {
            self.dismiss_transient_state();
            return vec![
                HostEffect::HidePanel,
                HostEffect::OpenAgentWindow {
                    select_session_id: None,
                    initial_prompt: None,
                },
            ];
        } else {
            return vec![toast_error(
                self.t("请先输入或选中文本", "Enter or select text first"),
            )];
        };

        let resolved_lang = target_lang
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                if is_tr {
                    resolve_translation_target_lang(
                        &self.query,
                        &resolved_text,
                        &self.settings.translation_target_lang,
                    )
                } else {
                    self.settings.translation_target_lang.clone()
                }
            });

        let Some(provider_cfg) = self.settings.active_ai_provider().cloned() else {
            self.ai_card_open = true;
            self.script_card_open = false;
            return vec![
                HostEffect::SendToUi(HostToUi::AiStreamUpdate(TranslationStateView {
                    mode,
                    status: "error".to_string(),
                    source_text: resolved_text,
                    target_lang: resolved_lang,
                    output: String::new(),
                    error: Some(
                        self.t(
                            "尚未配置 AI 服务商，请前往「设置 -> AI 与模型」添加。",
                            "No AI provider configured. Open Settings -> AI to add one.",
                        )
                        .to_string(),
                    ),
                    provider_name: None,
                    model: None,
                    can_replace: false,
                    citations: Vec::new(),
                    rag_notice: None,
                })),
                HostEffect::ResizePanel,
            ];
        };

        let secret_key = ai_provider_secret_key(&provider_cfg.id);
        let has_api_key = self.secrets.has_secret(&secret_key);
        let api_key = self.secrets.get_secret(&secret_key).ok().flatten();
        let can_replace = self
            .captured_context
            .as_ref()
            .is_some_and(|c| c.can_replace_in_place());

        self.cancel_ai_prompt();
        let generation = self.ai_request_gen;
        let cancel = Arc::new(AtomicBool::new(false));
        self.ai_cancel = Arc::clone(&cancel);
        self.ai_card_open = true;
        self.script_card_open = false;
        self.overlay = OverlayState::None;

        let provider_api_format = provider_cfg.resolved_api_format().to_string();
        let provider_view = TranslationProviderView {
            id: provider_cfg.id,
            name: provider_cfg.name,
            base_url: provider_cfg.base_url,
            model: provider_cfg.model,
            api_format: provider_api_format,
            has_api_key,
            active: true,
        };

        let (grounded_context, citations, rag_notice) = if !is_tr {
            let scope_dir = self.scope_stack.last().map(|s| PathBuf::from(&s.path));
            let selected_files: Vec<PathBuf> = match self.captured_context.as_ref() {
                Some(CapturedContext::SelectedFiles { paths, .. }) => {
                    paths.iter().map(PathBuf::from).collect()
                }
                _ => Vec::new(),
            };
            if scope_dir.is_some() || !selected_files.is_empty() {
                let conn = lumen::open_read(self.engine.db_path()).ok();
                let req = lumen::rag::RagRequest {
                    query: resolved_text.clone(),
                    scope_dir,
                    files: selected_files,
                    ..Default::default()
                };
                match lumen::rag::retrieve(conn.as_ref(), &req) {
                    Ok(ctx) if !ctx.citations.is_empty() => {
                        let count_str = ctx.citations.len().to_string();
                        let mut notice = crate::i18n::t_fmt(
                            &self.locale,
                            "rag.sources_header",
                            &[("count", count_str.as_str())],
                        );
                        if ctx.truncated {
                            notice.push_str(" · ");
                            notice.push_str(crate::i18n::t(&self.locale, "rag.excerpt_truncated"));
                        }
                        let views = ctx
                            .citations
                            .into_iter()
                            .map(|c| RagCitationView {
                                index: c.index,
                                path: c.path,
                                name: c.name,
                                pdf_page: c.pdf_page,
                                excerpt: c.excerpt,
                            })
                            .collect();
                        (Some(ctx.prompt_context), views, Some(notice))
                    }
                    Ok(ctx) => {
                        let empty_notice = if ctx.skipped_cloud > 0 {
                            crate::i18n::t_fmt(
                                &self.locale,
                                "rag.no_local_sources_cloud",
                                &[("count", &ctx.skipped_cloud.to_string())],
                            )
                        } else {
                            crate::i18n::t(&self.locale, "rag.no_local_sources").to_string()
                        };
                        (None, Vec::new(), Some(empty_notice))
                    }
                    Err(_) => (
                        None,
                        Vec::new(),
                        Some(crate::i18n::t(&self.locale, "rag.no_local_sources").to_string()),
                    ),
                }
            } else {
                (None, Vec::new(), None)
            }
        } else {
            (None, Vec::new(), None)
        };

        vec![
            HostEffect::StartAiPrompt {
                generation,
                mode,
                text: resolved_text,
                target_lang: resolved_lang,
                grounded_context,
                citations,
                rag_notice,
                provider: provider_view,
                api_key,
                can_replace,
                cancel,
            },
            HostEffect::ResizePanel,
        ]
    }

    fn handle_apply_ai_result(&mut self, action: &str, text: String) -> Vec<HostEffect> {
        if text.is_empty() {
            return Vec::new();
        }
        match action.trim() {
            "replace" => {
                let target_hwnd = self.last_foreground_hwnd;
                self.mark_clipboard_consumed_or_stripped();
                self.dismiss_transient_state();
                vec![
                    HostEffect::ReplaceForegroundSelection { target_hwnd, text },
                    HostEffect::HideFloatingPreview,
                    HostEffect::HidePanel,
                ]
            }
            "copy" => {
                self.mark_clipboard_consumed_or_stripped();
                vec![HostEffect::CopyText {
                    text,
                    toast_message: Some(
                        self.t("已复制到剪贴板", "Copied to clipboard").to_string(),
                    ),
                }]
            }
            other => vec![toast_error(if self.is_zh() {
                format!("不支持的 AI 操作：{other}")
            } else {
                format!("Unsupported AI action: {other}")
            })],
        }
    }

    fn handle_run_script(&mut self, id: &str) -> Vec<HostEffect> {
        let Some(entry) = self.scripts.entries().iter().find(|e| e.id == id).cloned() else {
            return vec![toast_error(self.t("未找到该脚本", "Script not found"))];
        };
        let argument = if let Some(placeholder) = entry.argument.clone() {
            match extract_script_argument(&self.query, &entry) {
                Some(arg) => Some(arg),
                None => {
                    return vec![HostEffect::SendToUi(HostToUi::ScriptArgumentPrompt {
                        script_id: entry.id,
                        title: entry.title,
                        alias: entry.alias,
                        placeholder,
                    })];
                }
            }
        } else {
            None
        };
        self.dispatch_script_execution(entry, argument)
    }

    fn handle_submit_script_argument(&mut self, id: &str, argument: String) -> Vec<HostEffect> {
        let Some(entry) = self.scripts.entries().iter().find(|e| e.id == id).cloned() else {
            return vec![toast_error(self.t("未找到该脚本", "Script not found"))];
        };
        let resolved_arg = (!argument.trim().is_empty()).then_some(argument);
        self.dispatch_script_execution(entry, resolved_arg)
    }

    fn dispatch_script_execution(
        &mut self,
        entry: ScriptEntry,
        argument: Option<String>,
    ) -> Vec<HostEffect> {
        let selected_paths = self
            .captured_context
            .as_ref()
            .map(|c| c.file_paths().to_vec())
            .unwrap_or_default();
        self.script_card_open = matches!(entry.mode, ScriptMode::FullOutput | ScriptMode::Inline);
        self.ai_card_open = false;
        self.overlay = OverlayState::None;
        let mut effects = vec![HostEffect::RunScript {
            entry,
            argument,
            selected_paths,
        }];
        if self.script_card_open {
            effects.push(HostEffect::ResizePanel);
        }
        effects
    }

    fn rescan_scripts(&mut self) {
        if !self.settings.scripts_enabled {
            self.scripts = ScriptCatalog::default();
            return;
        }
        let is_default_dir = self.settings_path == WinSettings::default_path();
        if is_default_dir || self.settings.scripts_folder.is_some() {
            self.scripts = ScriptCatalog::scan(self.settings.scripts_folder.as_deref());
        } else {
            self.scripts = ScriptCatalog::default();
        }
    }

    /// Processes Gemma download progress ticks pushed from the WinHTTP background thread.
    pub fn handle_gemma_download_progress(
        &mut self,
        pct: Option<u8>,
        message: String,
    ) -> Vec<HostEffect> {
        if !self.gemma_downloading {
            return Vec::new();
        }
        self.gemma_progress_pct = pct;
        self.gemma_status_msg = Some(message);
        let mut effects = Vec::new();
        self.push_settings_snapshot_into(&mut effects);
        effects
    }

    /// Processes Gemma asset download completion/cancellation/error on the host state machine.
    pub fn handle_gemma_download_finished(
        &mut self,
        result: Result<(), String>,
        cancelled: bool,
    ) -> Vec<HostEffect> {
        self.gemma_downloading = false;
        self.gemma_progress_pct = None;
        self.refresh_gemma_cache();
        let mut effects = Vec::new();
        match result {
            Ok(()) => {
                // Auto-enable and kick off initial local semantic/image indexing right after
                // verified download so one-click setup requires zero follow-up configuration.
                let was_enabled = self.settings.gemma_semantic_enabled;
                self.settings.gemma_semantic_enabled = true;
                self.sync_engine_embedding_config();
                if !was_enabled {
                    effects.extend(self.persist_settings());
                }
                self.gemma_status_msg = Some(
                    self.t(
                        "模型下载与校验完成，已自动启用并开始建立索引…",
                        "Models verified and enabled automatically. Starting indexing...",
                    )
                    .to_string(),
                );
                effects.push(toast_info(self.t(
                    "EmbeddingGemma 2 已自动配置并启用",
                    "EmbeddingGemma 2 configured and enabled automatically",
                )));
                if !self.gemma_indexing {
                    self.gemma_indexing = true;
                    effects.push(HostEffect::TriggerGemmaIndex);
                }
            }
            Err(_) if cancelled => {
                self.gemma_status_msg =
                    Some(self.t("下载已取消", "Download cancelled").to_string());
                effects.push(toast_info(self.t(
                    "已取消 EmbeddingGemma 2 下载",
                    "Cancelled EmbeddingGemma 2 download",
                )));
            }
            Err(err) => {
                self.gemma_status_msg = Some(if self.is_zh() {
                    format!("下载失败：{err}")
                } else {
                    format!("Download failed: {err}")
                });
                effects.push(toast_error(if self.is_zh() {
                    format!("EmbeddingGemma 2 下载失败：{err}")
                } else {
                    format!("EmbeddingGemma 2 download failed: {err}")
                }));
            }
        }
        self.push_settings_snapshot_into(&mut effects);
        effects
    }

    /// Processes background Gemma semantic/image batch indexing completion.
    pub fn handle_gemma_index_finished(
        &mut self,
        result: Result<(usize, usize), String>,
    ) -> Vec<HostEffect> {
        self.gemma_indexing = false;
        self.refresh_gemma_cache();
        let mut effects = Vec::new();
        match result {
            Ok((chunks, images)) => {
                self.gemma_status_msg = Some(if self.is_zh() {
                    format!("已索引 {chunks} 个语义切片与 {images} 张图片")
                } else {
                    format!("Indexed {chunks} semantic chunks and {images} images")
                });
                self.push_settings_snapshot_into(&mut effects);
                effects.push(toast_info(if self.is_zh() {
                    format!("Gemma 索引完成（{chunks} 个切片，{images} 张图片）")
                } else {
                    format!("Gemma index complete ({chunks} chunks, {images} images)")
                }));
            }
            Err(err) => {
                self.gemma_status_msg = Some(err.clone());
                self.push_settings_snapshot_into(&mut effects);
                effects.push(toast_error(if self.is_zh() {
                    format!("Gemma 索引失败：{err}")
                } else {
                    format!("Gemma indexing failed: {err}")
                }));
            }
        }
        effects
    }

    /// Processes background Local OpenAI embedding endpoint test completion.
    pub fn handle_local_openai_embedding_tested(
        &mut self,
        result: std::result::Result<usize, String>,
    ) -> Vec<HostEffect> {
        let mut effects = Vec::new();
        match result {
            Ok(dims) => {
                let summary = if self.is_zh() {
                    format!("连接成功（向量维度：{dims}）")
                } else {
                    format!("Connected ({dims} dims)")
                };
                self.local_openai_test_result = Some(summary.clone());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(summary));
            }
            Err(err) => {
                let summary = if self.is_zh() {
                    format!("连接失败：{err}")
                } else {
                    format!("Connection failed: {err}")
                };
                self.local_openai_test_result = Some(summary.clone());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_error(summary));
            }
        }
        effects
    }

    /// Prompts for an offline Gemma asset via `picker` and transitions into background import.
    pub fn pick_and_import_offline_gemma_with(
        &mut self,
        picker: &dyn OfflineGemmaDialogAdapter,
    ) -> Vec<HostEffect> {
        let Some(path) = picker.pick_offline_gemma_file() else {
            return Vec::new();
        };
        self.begin_offline_gemma_import(path)
    }

    /// Transitions state for a selected offline Gemma asset path and emits the background import effect.
    pub fn begin_offline_gemma_import(&mut self, src_path: PathBuf) -> Vec<HostEffect> {
        self.gemma_status_msg = Some(
            self.t(
                "正在校验并导入本地 Gemma 文件…",
                "Verifying and importing local Gemma asset...",
            )
            .to_string(),
        );
        vec![
            self.settings_snapshot_effect(),
            HostEffect::ImportOfflineGemmaFile {
                src_path,
                gemma_home: self.gemma_home_dir(),
            },
        ]
    }

    /// Processes background offline Gemma asset import completion on the host state machine.
    pub fn handle_offline_gemma_imported(
        &mut self,
        result: std::result::Result<OfflineGemmaImportKind, String>,
    ) -> Vec<HostEffect> {
        self.refresh_gemma_cache();
        let mut effects = Vec::new();
        match result {
            Ok(kind) => {
                let kind_label = match kind {
                    OfflineGemmaImportKind::Model => {
                        self.t("EmbeddingGemma 2 文本模型", "EmbeddingGemma 2 text model")
                    }
                    OfflineGemmaImportKind::Projector => self.t(
                        "EmbeddingGemma 2 图像投影模型",
                        "EmbeddingGemma 2 image projector",
                    ),
                    OfflineGemmaImportKind::RuntimeArchive => {
                        self.t("llama.cpp 运行时组件", "llama.cpp runtime")
                    }
                };
                let msg = if self.is_zh() {
                    format!("已校验并导入 {kind_label}")
                } else {
                    format!("Verified and imported {kind_label}")
                };
                self.gemma_status_msg = Some(msg.clone());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(msg));
            }
            Err(err) => {
                let msg = if self.is_zh() {
                    format!("导入本地 Gemma 文件失败：{err}")
                } else {
                    format!("Offline Gemma import failed: {err}")
                };
                self.gemma_status_msg = Some(msg.clone());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_error(msg));
            }
        }
        effects
    }

    /// Processes background update feed check results.
    pub fn handle_update_check_completed(
        &mut self,
        outcome: UpdateCheckOutcome,
    ) -> Vec<HostEffect> {
        self.handle_update_check_completed_with_mode(outcome, false)
    }

    /// Processes background update feed check results; when `silent` is `true` (startup auto-check),
    /// only new-version availability emits a toast while up-to-date and transient errors stay silent.
    pub fn handle_update_check_completed_with_mode(
        &mut self,
        outcome: UpdateCheckOutcome,
        silent: bool,
    ) -> Vec<HostEffect> {
        let is_zh = self.is_zh();
        let msg = localized_update_status_message(&outcome, is_zh);
        match outcome {
            UpdateCheckOutcome::Available(manifest) => {
                self.last_update_check_at = Some(current_unix_ms());
                let ver = manifest.version.clone();
                self.update_manifest = Some(manifest.clone());
                self.update_status = UpdateStatusView {
                    state: "available".to_string(),
                    latest_version: Some(ver),
                    notes: (!manifest.notes.trim().is_empty()).then_some(manifest.notes),
                    download_url: Some(manifest.url),
                    expected_sha256: Some(manifest.sha256),
                    installer_path: None,
                    sha256_verified: false,
                    error: None,
                };
                let mut effects = vec![toast_info(msg)];
                self.push_settings_snapshot_into(&mut effects);
                effects
            }
            UpdateCheckOutcome::UpToDate { latest, .. } => {
                self.last_update_check_at = Some(current_unix_ms());
                self.update_manifest = None;
                self.update_status = UpdateStatusView {
                    state: "up_to_date".to_string(),
                    latest_version: Some(latest),
                    ..UpdateStatusView::default()
                };
                let mut effects = Vec::new();
                self.push_settings_snapshot_into(&mut effects);
                if !silent {
                    effects.push(toast_info(msg));
                }
                effects
            }
            UpdateCheckOutcome::Error(err) => {
                if silent {
                    return Vec::new();
                }
                self.last_update_check_at = Some(current_unix_ms());
                let localized_err = localize_updater_error(&err, is_zh);
                self.update_status = UpdateStatusView {
                    state: "error".to_string(),
                    error: Some(localized_err),
                    ..UpdateStatusView::default()
                };
                let mut effects = vec![toast_error(msg)];
                self.push_settings_snapshot_into(&mut effects);
                effects
            }
        }
    }

    /// Processes verified installer download completion.
    pub fn handle_update_download_completed(
        &mut self,
        result: Result<PathBuf, String>,
    ) -> Vec<HostEffect> {
        let is_zh = self.is_zh();
        match result {
            Ok(path) => {
                self.update_status.state = "downloaded".to_string();
                self.update_status.sha256_verified = true;
                self.update_status.installer_path = Some(path.to_string_lossy().into_owned());
                self.update_status.error = None;
                vec![
                    self.settings_snapshot_effect(),
                    toast_info(self.t(
                        "已下载并校验更新安装包，可立即安装",
                        "Verified update installer is ready to install",
                    )),
                ]
            }
            Err(err) => {
                let localized_err = localize_updater_error(&err, is_zh);
                self.update_status.state = "error".to_string();
                self.update_status.sha256_verified = false;
                self.update_status.installer_path = None;
                self.update_status.error = Some(localized_err.clone());
                vec![
                    self.settings_snapshot_effect(),
                    toast_error(if is_zh {
                        format!("下载更新失败：{localized_err}")
                    } else {
                        format!("Update download failed: {localized_err}")
                    }),
                ]
            }
        }
    }
}

fn mft_volume_to_view(vol: &NtfsVolumeInfo) -> MftVolumeView {
    let access_state = match vol.access_state {
        MftAccessState::Available => "available",
        MftAccessState::RequiresElevation => "requires_elevation",
        MftAccessState::NotNtfs => "not_ntfs",
        MftAccessState::Unavailable => "unavailable",
    };
    MftVolumeView {
        drive_letter: vol.drive_letter.clone(),
        root_path: vol.root_path.clone(),
        volume_label: vol.volume_label.clone(),
        filesystem: vol.filesystem.clone(),
        mft_accessible: vol.mft_accessible,
        access_state: access_state.to_string(),
        fallback_reason: vol.fallback_reason.clone(),
    }
}

fn ai_provider_secret_key(provider_id: &str) -> String {
    format!("ai-provider:{provider_id}")
}

fn clipboard_command_tail(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('@') {
        return None;
    }
    let lower = trimmed.to_lowercase();
    for prefix in ["cb", "clip", "剪贴板"] {
        if lower == prefix {
            return Some("");
        }
        if lower.starts_with(prefix) {
            let tail = &trimmed[prefix.len()..];
            if let Some(first) = tail.chars().next()
                && first.is_whitespace()
            {
                return Some(tail.trim());
            }
        }
    }
    None
}

fn extract_script_argument(query: &str, entry: &ScriptEntry) -> Option<String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_lowercase();
    for trigger in [&entry.alias, &entry.title] {
        let t_clean = trigger.trim();
        if t_clean.is_empty() {
            continue;
        }
        let t_lower = t_clean.to_lowercase();
        if let Some(rest) = lower.strip_prefix(&t_lower)
            && rest.starts_with(char::is_whitespace)
        {
            let arg = trimmed[t_clean.len()..].trim();
            if !arg.is_empty() {
                return Some(arg.to_string());
            }
        }
    }
    None
}

fn read_safe_clipboard_for_snippet() -> Option<String> {
    #[cfg(windows)]
    {
        if crate::clipboard::is_current_clipboard_sensitive() {
            return None;
        }
        crate::clipboard::read_clipboard_text_if_safe()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

fn initial_clipboard_seq() -> u32 {
    #[cfg(windows)]
    {
        unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() }
    }
    #[cfg(not(windows))]
    {
        0
    }
}

fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn normalize_cmp_path(path: &str) -> String {
    let replaced = path.trim().replace('/', "\\");
    let stripped = replaced.strip_prefix(r"\\?\").unwrap_or(&replaced);
    stripped.trim_end_matches('\\').to_ascii_lowercase()
}

/// Parses a `window:<slug>` identifier produced by `WindowCommand::id()`.
pub fn parse_window_command_id(id: &str) -> Option<WindowCommand> {
    match id.trim() {
        "window:left-half" => Some(WindowCommand::LeftHalf),
        "window:right-half" => Some(WindowCommand::RightHalf),
        "window:top-half" => Some(WindowCommand::TopHalf),
        "window:bottom-half" => Some(WindowCommand::BottomHalf),
        "window:maximize" => Some(WindowCommand::Maximize),
        "window:center" => Some(WindowCommand::Center),
        "window:almost-maximize" => Some(WindowCommand::AlmostMaximize),
        "window:next-display" => Some(WindowCommand::NextDisplay),
        "window:previous-display" => Some(WindowCommand::PreviousDisplay),
        "window:restore" => Some(WindowCommand::Restore),
        "window:auto-tile" => Some(WindowCommand::AutoTile),
        "window:top-third" => Some(WindowCommand::TopThird),
        "window:middle-third" => Some(WindowCommand::MiddleThird),
        "window:bottom-third" => Some(WindowCommand::BottomThird),
        "window:top-two-thirds" => Some(WindowCommand::TopTwoThirds),
        "window:bottom-two-thirds" => Some(WindowCommand::BottomTwoThirds),
        other => {
            let suffix = other.strip_prefix("window:auto-tile-")?;
            let weights: Vec<u8> = suffix
                .split('-')
                .map(|part| part.parse::<u8>().ok())
                .collect::<Option<Vec<_>>>()?;
            WindowSplitRatio::new(weights).map(WindowCommand::AutoTileRatio)
        }
    }
}

fn toast_info(message: impl Into<String>) -> HostEffect {
    HostEffect::SendToUi(HostToUi::Toast {
        message: message.into(),
        is_error: false,
    })
}

fn toast_error(message: impl Into<String>) -> HostEffect {
    HostEffect::SendToUi(HostToUi::Toast {
        message: message.into(),
        is_error: true,
    })
}

#[cfg(any(windows, test))]
fn build_tray_menu_state(
    zh: bool,
    index_status: &crate::protocol::IndexStatusView,
    update_status: &UpdateStatusView,
) -> crate::tray::TrayMenuState {
    let status_line = if index_status.indexing_paused {
        if index_status.total_items > 0 {
            if zh {
                format!("索引已暂停 · {} 项", index_status.total_items)
            } else {
                format!("Indexing Paused · {} items", index_status.total_items)
            }
        } else if zh {
            "索引已暂停".to_string()
        } else {
            "Indexing Paused".to_string()
        }
    } else if index_status.indexing {
        if index_status.total_items > 0 {
            if zh {
                format!("正在索引… · {} 项", index_status.total_items)
            } else {
                format!("Indexing… · {} items", index_status.total_items)
            }
        } else if zh {
            "正在索引…".to_string()
        } else {
            "Indexing…".to_string()
        }
    } else if index_status.ready {
        if zh {
            format!("索引就绪 · {} 项", index_status.total_items)
        } else {
            format!("Index Ready · {} items", index_status.total_items)
        }
    } else if zh {
        "索引未就绪".to_string()
    } else {
        "Index Not Ready".to_string()
    };

    let detail_line = if index_status.watcher_state == "failed" {
        Some(if zh {
            "文件监听异常".to_string()
        } else {
            "File watcher error".to_string()
        })
    } else if let Some(scan) = index_status.scan_progress.as_ref() {
        match scan.total {
            Some(total) if total > 0 => Some(if zh {
                format!("扫描进度：{} / {}", scan.processed, total)
            } else {
                format!("Scanning: {} / {}", scan.processed, total)
            }),
            _ if scan.processed > 0 => Some(if zh {
                format!("已扫描 {} 项", scan.processed)
            } else {
                format!("Scanned {} items", scan.processed)
            }),
            _ => None,
        }
    } else if index_status.documents > 0 {
        Some(if zh {
            format!("已索引正文 {} 篇", index_status.documents)
        } else {
            format!("{} indexed documents", index_status.documents)
        })
    } else {
        None
    };

    let update_available_version = if update_status.state == "available" {
        update_status.latest_version.clone()
    } else {
        None
    };

    crate::tray::TrayMenuState {
        zh,
        locale: Some(if zh { "zh-Hans" } else { "en" }.to_string()),
        status_line,
        detail_line,
        update_available_version,
    }
}

fn merge_quick_switch_folders(
    pinned: &[QuickSwitchFolder],
    explorer: Vec<QuickSwitchFolder>,
) -> Vec<QuickSwitchFolder> {
    let mut seen = HashSet::new();
    let mut merged = Vec::with_capacity(pinned.len() + explorer.len());
    for folder in pinned.iter().cloned().chain(explorer) {
        let key = quick_switch_dedupe_key(&folder.path);
        if !key.is_empty() && seen.insert(key) {
            merged.push(folder);
        }
    }
    merged
}

fn quick_switch_dedupe_key(path: &str) -> String {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() == 3 && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/') {
        return format!("{}:\\", (bytes[0] as char).to_ascii_lowercase());
    }
    if trimmed == "/" {
        return "/".to_string();
    }
    trimmed.trim_end_matches(['\\', '/']).to_ascii_lowercase()
}

fn folder_display_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| path.to_string())
}

fn row_is_directory(row: &ResultRow, path: &str) -> bool {
    if row.kind == ResultKind::QuickSwitchFolder || row.symbol.as_deref() == Some("folder") {
        return true;
    }
    if row
        .category_badge
        .as_deref()
        .is_some_and(|badge| badge.eq_ignore_ascii_case("folder"))
    {
        return true;
    }
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

/// Scales logical DIP pixels by Windows `dpi` (`96` = 100%).
pub fn scale_logical_px(logical: i32, dpi: u32) -> i32 {
    let effective_dpi = dpi.max(96) as i64;
    ((logical as i64 * effective_dpi + 48) / 96) as i32
}

/// Computes `(x, y, width, height)` in physical pixels inside `work_area` `(left, top, right, bottom)`.
pub fn compute_panel_window_rect(
    work_area: (i32, i32, i32, i32),
    logical_size: (i32, i32),
    dpi: u32,
) -> (i32, i32, i32, i32) {
    let (left, top, right, bottom) = work_area;
    let avail_w = (right - left).max(320);
    let avail_h = (bottom - top).max(240);

    let phys_w = scale_logical_px(logical_size.0, dpi).min(avail_w);
    let phys_h = scale_logical_px(logical_size.1, dpi).min(avail_h);

    let x = left + (avail_w - phys_w) / 2;
    let preferred_y = top + ((avail_h as f64) * 0.20) as i32;
    let max_y = (bottom - phys_h).max(top);
    let y = preferred_y.clamp(top, max_y);

    (x, y, phys_w, phys_h)
}

/// Computes `(x, y, width, height)` in physical pixels inside `work_area` `(left, top, right, bottom)`,
/// restoring `saved_pos` (clamped inside `work_area`) when present or defaulting to centered placement.
pub fn compute_restored_panel_rect(
    work_area: (i32, i32, i32, i32),
    saved_pos: Option<(i32, i32)>,
    logical_size: (i32, i32),
    dpi: u32,
) -> (i32, i32, i32, i32) {
    let (default_x, default_y, phys_w, phys_h) =
        compute_panel_window_rect(work_area, logical_size, dpi);
    let Some((saved_x, saved_y)) = saved_pos else {
        return (default_x, default_y, phys_w, phys_h);
    };
    let (left, top, right, bottom) = work_area;
    let max_x = (right - phys_w).max(left);
    let max_y = (bottom - phys_h).max(top);
    (
        saved_x.clamp(left, max_x),
        saved_y.clamp(top, max_y),
        phys_w,
        phys_h,
    )
}

/// Normalizes a monitor device name or fallback frame into a stable per-monitor position key.
pub fn format_monitor_key(device_name: &str, monitor_rect: (i32, i32, i32, i32)) -> String {
    let trimmed = device_name.trim_matches('\0').trim();
    if !trimmed.is_empty() {
        format!("display:{trimmed}")
    } else {
        let (left, top, right, bottom) = monitor_rect;
        format!("frame:{left},{top},{},{}", right - left, bottom - top)
    }
}

/// Computes `(x, y, width, height)` when dynamically resizing the launcher panel inside
/// `work_area`, preserving horizontal anchor (`cur_left + cur_width / 2`) symmetrically
/// when width expands/shrinks (e.g. 680 <-> 860px preview) and clamping strictly inside `rcWork`.
pub fn compute_resized_window_rect(
    work_area: (i32, i32, i32, i32),
    current_rect: Option<(i32, i32, i32)>,
    logical_size: (i32, i32),
    dpi: u32,
) -> (i32, i32, i32, i32) {
    let (left, top, right, bottom) = work_area;
    let avail_w = (right - left).max(320);
    let avail_h = (bottom - top).max(240);

    let phys_w = scale_logical_px(logical_size.0, dpi).min(avail_w);
    let phys_h = scale_logical_px(logical_size.1, dpi).min(avail_h);

    let max_x = (right - phys_w).max(left);
    let max_y = (bottom - phys_h).max(top);
    let preferred_y = top + ((avail_h as f64) * 0.20) as i32;

    let (raw_x, raw_y) = match current_rect {
        Some((cur_left, cur_top, cur_width)) => {
            let anchor_center_x = cur_left + cur_width.max(1) / 2;
            (anchor_center_x - phys_w / 2, cur_top)
        }
        None => (left + (avail_w - phys_w) / 2, preferred_y),
    };

    (
        raw_x.clamp(left, max_x),
        raw_y.clamp(top, max_y),
        phys_w,
        phys_h,
    )
}

/// Formats the `HKCU\...\Run\Lumen` command line so Windows sign-in starts Lumen silently in tray.
pub fn format_launch_at_login_command(exe: &Path) -> String {
    format!("\"{}\" --background", exe.display())
}

/// Enables or disables launching Lumen silently (`--background`) at Windows sign-in (`HKCU\...\Run\Lumen`).
fn set_launch_at_login_background(enabled: bool) -> Result<()> {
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
            let command = format_launch_at_login_command(&exe);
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
        anyhow::bail!("Launch at login is only supported on Windows")
    }
}

#[cfg(windows)]
pub(crate) fn is_transparency_enabled() -> bool {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::w;

    let mut value: u32 = 1;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("EnableTransparency"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        true
    } else {
        value != 0
    }
}

#[cfg(windows)]
pub(crate) fn apply_dwm_window_theme_and_backdrop(
    hwnd: windows::Win32::Foundation::HWND,
    dark_mode: bool,
    backdrop: windows::Win32::Graphics::Dwm::DWM_SYSTEMBACKDROP_TYPE,
) -> bool {
    use windows::Win32::Graphics::Dwm::{
        DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE, DWMSBT_NONE,
        DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
        DWMWCP_ROUND, DwmExtendFrameIntoClientArea, DwmSetWindowAttribute,
    };
    use windows::Win32::UI::Controls::MARGINS;

    let corner = DWMWCP_ROUND;
    let dark_val: i32 = i32::from(dark_mode);
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
            std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark_val as *const i32).cast(),
            std::mem::size_of::<i32>() as u32,
        );
    }

    if is_transparency_enabled() {
        let full_margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let frame_ok = unsafe { DwmExtendFrameIntoClientArea(hwnd, &full_margins) }.is_ok();
        let backdrop_ok = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                (&backdrop as *const DWM_SYSTEMBACKDROP_TYPE).cast(),
                std::mem::size_of::<DWM_SYSTEMBACKDROP_TYPE>() as u32,
            )
        }
        .is_ok();
        if frame_ok && backdrop_ok {
            return true;
        }
    }

    let zero_margins = MARGINS {
        cxLeftWidth: 0,
        cxRightWidth: 0,
        cyTopHeight: 0,
        cyBottomHeight: 0,
    };
    let none_backdrop = DWMSBT_NONE;
    unsafe {
        let _ = DwmExtendFrameIntoClientArea(hwnd, &zero_margins);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&none_backdrop as *const DWM_SYSTEMBACKDROP_TYPE).cast(),
            std::mem::size_of::<DWM_SYSTEMBACKDROP_TYPE>() as u32,
        );
    }
    false
}

#[cfg(windows)]
mod windows_host {
    use super::*;
    use crate::actions::{RecycleBinOutcome, open_validated_url, perform_deferred_shell_action};
    use crate::agent_window::AgentWindow;
    use crate::clipboard::{
        CapturedClipboardPayload, capture_clipboard_payload_if_safe,
        is_current_clipboard_sensitive, last_internal_clipboard_seq, read_clipboard_text_if_safe,
        restore_clipboard_item_with_seq, write_clipboard_text_with_seq,
    };
    use crate::engine::EngineEvent;
    use crate::gemma_runtime::{
        GEMMA_MODEL_FILENAME, GEMMA_MODEL_SHA256, GEMMA_MODEL_SIZE, GEMMA_PROJECTOR_FILENAME,
        GEMMA_PROJECTOR_SHA256, GEMMA_PROJECTOR_SIZE, GemmaMirror, download_verified_file,
        import_offline_gemma_asset, install_verified_runtime_archive, model_download_url,
        projector_download_url, runtime_archive_spec, verify_file_size_and_sha256,
    };
    use crate::hotkey::HotKeyRegistration;
    use crate::icons::load_embedded_app_icon;
    use crate::preview::hydrate_cloud_placeholder;
    use crate::protocol::{IndexStatusView, ScriptOutputView};
    use crate::quicklook::{
        QuickLookHook, resolve_quicklook_selected_path_for_tab,
        set_quicklook_floating_preview_state,
    };
    use crate::scripts::execute_script_with_selected_paths;
    use crate::search::{
        apply_frecency_bonus, hit_to_row_with_options, plan_lane2_query, score_for_hit,
    };
    use crate::security::ensure_private_dir;
    use crate::selection::Win32SelectionAdapter;
    use crate::settings_window::SettingsWindow;
    use crate::translation::{list_models, test_provider};
    use crate::tray::{
        CMD_TRAY_CHECK_UPDATES, CMD_TRAY_QUIT, CMD_TRAY_REINDEX, CMD_TRAY_SETTINGS, CMD_TRAY_SHOW,
        CMD_TRAY_TRANSLATE, TrayController,
    };
    use crate::updater::{
        check_for_updates_for_channel, download_verified_installer, launch_verified_installer,
    };
    use crate::webview::{WebViewConfig, WebViewHost};
    use lumen::Mode;
    use std::cell::{Cell, RefCell};
    use std::collections::HashSet;
    use std::rc::Rc;
    use std::sync::Condvar;
    use std::sync::atomic::AtomicIsize;
    use std::sync::mpsc::{self, Receiver, Sender};
    use windows::Win32::Foundation::{
        COLORREF, CloseHandle, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GetLastError, HANDLE,
        HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, RPC_E_CHANGED_MODE, S_FALSE, S_OK, WPARAM,
    };
    use windows::Win32::Graphics::Dwm::{
        DWM_WINDOW_CORNER_PREFERENCE, DWMSBT_TRANSIENTWINDOW, DWMWA_USE_IMMERSIVE_DARK_MODE,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
    };
    use windows::Win32::Graphics::Gdi::{
        BLACK_BRUSH, BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect,
        GetMonitorInfoW, GetStockObject, HBRUSH, HDC, HGDIOBJ, HMONITOR, InvalidateRect,
        MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW, MonitorFromPoint, MonitorFromWindow,
        PAINTSTRUCT,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::System::DataExchange::{
        AddClipboardFormatListener, GetClipboardSequenceNumber, RemoveClipboardFormatListener,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, GetDpiForWindow,
        MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
        KEYEVENTF_KEYUP, ReleaseCapture, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_DOWN, VK_ESCAPE,
        VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_MENU, VK_RCONTROL, VK_RMENU, VK_RSHIFT,
        VK_RWIN, VK_SHIFT, VK_SPACE, VK_UP, VK_V,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FileOpenDialog, IFileOpenDialog,
        SIGDN_FILESYSPATH,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, CREATESTRUCTW, CreateWindowExW, DBT_DEVICEARRIVAL,
        DBT_DEVICEREMOVECOMPLETE, DBT_DEVNODES_CHANGED, DefWindowProcW, DestroyWindow,
        DispatchMessageW, EVENT_SYSTEM_FOREGROUND, FindWindowW, GA_ROOT, GW_HWNDNEXT, GWL_EXSTYLE,
        GWLP_USERDATA, GetAncestor, GetClassNameW, GetClientRect, GetCursorPos,
        GetForegroundWindow, GetMessageW, GetTopWindow, GetWindow, GetWindowLongPtrW,
        GetWindowLongW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
        GetWindowThreadProcessId, HTCAPTION, HWND_TOPMOST, IDC_ARROW, IDOK, IsChild, IsIconic,
        IsWindow, IsWindowVisible, KillTimer, LoadCursorW, MB_ICONERROR, MB_ICONINFORMATION, MB_OK,
        MB_OKCANCEL, MSG, MessageBoxW, OBJID_WINDOW, PostMessageW, PostQuitMessage,
        RegisterClassExW, SW_HIDE, SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER, SWP_SHOWWINDOW,
        SendMessageW, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos,
        SetWindowTextW, ShowWindow, TranslateMessage, WA_INACTIVE, WINEVENT_OUTOFCONTEXT,
        WINEVENT_SKIPOWNPROCESS, WM_ACTIVATE, WM_APP, WM_CLIPBOARDUPDATE, WM_CLOSE, WM_COMMAND,
        WM_DESTROY, WM_DEVICECHANGE, WM_DPICHANGED, WM_ENDSESSION, WM_ERASEBKGND, WM_HOTKEY,
        WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_LBUTTONUP, WM_NCCREATE,
        WM_NCDESTROY, WM_NCLBUTTONDOWN, WM_PAINT, WM_QUERYENDSESSION, WM_RBUTTONUP, WM_SETFOCUS,
        WM_SETTINGCHANGE, WM_SIZE, WM_TIMER, WNDCLASSEXW, WS_CAPTION, WS_CLIPCHILDREN,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
    };
    use windows::core::{HSTRING, PCWSTR, PWSTR, w};

    const TRAY_NIN_SELECT: u32 = 0x0400;
    const WM_POWERBROADCAST: u32 = 0x0218;
    const PBT_APMPOWERSTATUSCHANGE: usize = 0x000A;

    const HOTKEY_ID: i32 = 0x4C55;
    const DEVICE_CHANGE_TIMER_ID: usize = 0x4C56;
    const DEVICE_CHANGE_DEBOUNCE_MS: u32 = 450;
    const WM_APP_TRAY: u32 = WM_APP + 1;
    const WM_APP_WEB_MESSAGE: u32 = WM_APP + 2;
    const WM_APP_ENGINE_EVENT: u32 = WM_APP + 3;
    const WM_APP_SHOW_EXISTING: u32 = WM_APP + 4;
    const WM_APP_PREVIEW_EVENT: u32 = WM_APP + 5;
    const WM_APP_AI_EVENT: u32 = WM_APP + 6;
    const WM_APP_SCRIPT_EVENT: u32 = WM_APP + 7;
    const WM_APP_AUX_EVENT: u32 = WM_APP + 8;
    const WM_APP_SEARCH_EVENT: u32 = WM_APP + 9;
    const WM_APP_QUICKLOOK_TRIGGER: u32 = WM_APP + 10;
    const WM_APP_AGENT_EVENT: u32 = WM_APP + 11;

    const MAIN_CLASS_NAME: PCWSTR = w!("LumenWinLauncherHost");
    const MAIN_WINDOW_TITLE: PCWSTR = w!("Lumen");
    const FLOATING_CLASS_NAME: PCWSTR = w!("LumenWinFloatingPreview");
    const FLOATING_WINDOW_TITLE: PCWSTR = w!("Lumen Preview");
    const FLOATING_WINDOW_TITLE_ZH: PCWSTR = w!("Lumen 预览");
    const SINGLE_INSTANCE_MUTEX: PCWSTR = w!("Local\\LumenWinLauncher");

    unsafe extern "system" {
        fn CreateMutexW(
            lp_mutex_attributes: *const core::ffi::c_void,
            b_initial_owner: i32,
            lp_name: PCWSTR,
        ) -> *mut core::ffi::c_void;
        fn GetUserDefaultLocaleName(lp_locale_name: *mut u16, cch_locale_name: i32) -> i32;
    }

    enum PreviewWorkerMsg {
        Hydration(PreviewHydrationMsg),
        Render(PreviewRenderResultMsg),
    }

    struct AsyncSearchJob {
        generation: u64,
        state: QueryState,
        lane1_rows: Vec<ResultRow>,
        settings: WinSettings,
        captured_context: Option<CapturedContext>,
        locale: String,
        frecency: FrecencyStore,
        now_ms: u64,
    }

    struct PreviewRenderJob {
        generation: u64,
        path: String,
        query: Option<String>,
        sheet_index: usize,
        page: usize,
        locale: String,
        floating: bool,
        allow_cloud_download: bool,
        debounce_ms: u64,
    }

    struct AiStreamMsg {
        generation: u64,
        state: TranslationStateView,
        transient: Option<lumen::agent::types::TransientTurnSnapshot>,
    }

    enum AgentUiMsg {
        ForwardEvent(String),
        Escalate {
            session_id: String,
            event_json: String,
        },
    }

    struct AiPromptTask {
        generation: u64,
        mode: String,
        text: String,
        target_lang: String,
        grounded_context: Option<String>,
        citations: Vec<RagCitationView>,
        rag_notice: Option<String>,
        provider: TranslationProviderView,
        api_key: Option<String>,
        can_replace: bool,
        cancel: Arc<AtomicBool>,
    }

    enum AuxHostEvent {
        AppsDiscovered(AppCatalog),
        ScriptsLoaded(ScriptCatalog),
        CurrencyUpdated {
            result: Result<CurrencyRateStore, String>,
            notify_user: bool,
        },
        BookmarksUpdated(BookmarkLibrary),
        AiModels {
            models: Vec<String>,
            error: Option<String>,
        },
        AiProviderTest {
            name: String,
            result: Result<(), String>,
        },
        GemmaDownloadProgress {
            pct: Option<u8>,
            message: String,
        },
        GemmaDownloadFinished {
            result: Result<(), String>,
            cancelled: bool,
        },
        GemmaIndexFinished {
            result: Result<(usize, usize), String>,
        },
        GemmaSessionWarmed,
        LocalOpenAiEmbeddingTested {
            result: std::result::Result<usize, String>,
        },
        OfflineGemmaImported {
            result: std::result::Result<OfflineGemmaImportKind, String>,
        },
        UpdateCheckCompleted(UpdateCheckOutcome),
        AutoUpdateCheckCompleted(UpdateCheckOutcome),
        UpdateDownloadCompleted(Result<PathBuf, String>),
        EmptyRecycleBinFinished(Result<RecycleBinOutcome, String>),
        ContentScopePreviewReady(Result<ContentScopePreviewView, String>),
        FileDiagnosisReady(FileDiagnosisView),
        ExternalVolumesRefreshed(Vec<ExternalVolumeView>),
        SettingsProbesReady {
            mft_volumes: Vec<NtfsVolumeInfo>,
            ocr_languages: Vec<String>,
            gemma_home: GemmaHomeStatus,
            gemma_counts: (u64, u64),
            external_volumes: Vec<ExternalVolumeView>,
        },
        ActionError(String),
    }

    struct SingleInstanceGuard(HANDLE);
    impl SingleInstanceGuard {
        fn acquire() -> Result<Option<Self>> {
            let raw = unsafe { CreateMutexW(core::ptr::null(), 0, SINGLE_INSTANCE_MUTEX) };
            let handle = HANDLE(raw);
            if handle.is_invalid() {
                return Err(windows::core::Error::from_thread().into());
            }
            if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
                unsafe {
                    let _ = CloseHandle(handle);
                }
                return Ok(None);
            }
            Ok(Some(Self(handle)))
        }
    }
    impl Drop for SingleInstanceGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    struct OleStaGuard(bool);
    impl OleStaGuard {
        fn enter() -> Result<Self> {
            match unsafe { OleInitialize(None) } {
                Ok(()) => Ok(Self(true)),
                Err(err) if err.code() == RPC_E_CHANGED_MODE => Ok(Self(false)),
                Err(err) => Err(err.into()),
            }
        }
    }
    impl Drop for OleStaGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { OleUninitialize() };
            }
        }
    }

    struct CellFlagGuard<'a>(&'a Cell<bool>);
    impl<'a> CellFlagGuard<'a> {
        fn enter(flag: &'a Cell<bool>) -> Self {
            flag.set(true);
            Self(flag)
        }
    }
    impl Drop for CellFlagGuard<'_> {
        fn drop(&mut self) {
            self.0.set(false);
        }
    }

    struct ComStaGuard;
    impl ComStaGuard {
        fn enter() -> Result<Self> {
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            hr.ok()?;
            Ok(Self)
        }
    }
    impl Drop for ComStaGuard {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }

    struct Win32OfflineGemmaDialog<'a> {
        owner: Option<HWND>,
        title: &'a str,
    }

    impl OfflineGemmaDialogAdapter for Win32OfflineGemmaDialog<'_> {
        fn pick_offline_gemma_file(&self) -> Option<PathBuf> {
            struct FlexCoGuard(bool);
            impl Drop for FlexCoGuard {
                fn drop(&mut self) {
                    if self.0 {
                        unsafe { CoUninitialize() };
                    }
                }
            }
            struct PwstrGuard(PWSTR);
            impl Drop for PwstrGuard {
                fn drop(&mut self) {
                    if !self.0.is_null() {
                        unsafe { CoTaskMemFree(Some(self.0.0.cast())) };
                    }
                }
            }

            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            let _co = if hr == S_OK || hr == S_FALSE {
                FlexCoGuard(true)
            } else if hr == RPC_E_CHANGED_MODE {
                FlexCoGuard(false)
            } else {
                return None;
            };

            let dialog: IFileOpenDialog =
                unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) }.ok()?;
            let mut opts = unsafe { dialog.GetOptions() }.ok()?;
            opts |= FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_FILEMUSTEXIST;
            unsafe { dialog.SetOptions(opts) }.ok()?;

            let filter_pairs = parse_win32_filter_specs(OFFLINE_GEMMA_FILE_FILTER);
            let filter_hstrings: Vec<(HSTRING, HSTRING)> = filter_pairs
                .into_iter()
                .map(|(name, spec)| (HSTRING::from(name), HSTRING::from(spec)))
                .collect();
            let filter_specs: Vec<COMDLG_FILTERSPEC> = filter_hstrings
                .iter()
                .map(|(name, spec)| COMDLG_FILTERSPEC {
                    pszName: PCWSTR(name.as_ptr()),
                    pszSpec: PCWSTR(spec.as_ptr()),
                })
                .collect();
            if !filter_specs.is_empty() {
                let _ = unsafe { dialog.SetFileTypes(&filter_specs) };
                let _ = unsafe { dialog.SetFileTypeIndex(1) };
            }

            let trimmed_title = self.title.trim();
            if !trimmed_title.is_empty() {
                let title_h = HSTRING::from(trimmed_title);
                let _ = unsafe { dialog.SetTitle(&title_h) };
            }

            if unsafe { dialog.Show(self.owner) }.is_err() {
                return None;
            }
            let item = unsafe { dialog.GetResult() }.ok()?;
            let pwstr = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.ok()?;
            let _pwstr_guard = PwstrGuard(pwstr);
            if pwstr.is_null() {
                return None;
            }
            let path_str = unsafe { pwstr.to_string() }.ok()?;
            let trimmed = path_str.trim();
            (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
        }
    }

    struct BrushGuard(HBRUSH);
    impl Drop for BrushGuard {
        fn drop(&mut self) {
            if !self.0.0.is_null() {
                unsafe {
                    let _ = DeleteObject(HGDIOBJ(self.0.0));
                }
            }
        }
    }

    struct HandleGuard(HANDLE);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    pub fn enable_per_monitor_dpi() -> bool {
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_ok() }
    }

    pub fn monitor_info_and_dpi(
        monitor: HMONITOR,
        fallback_hwnd: Option<HWND>,
    ) -> (String, (i32, i32, i32, i32), u32) {
        let mut info_ex = MONITORINFOEXW {
            monitorInfo: MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFOEXW>() as u32,
                ..Default::default()
            },
            szDevice: [0u16; 32],
        };
        let (monitor_key, work_area) = if unsafe {
            GetMonitorInfoW(monitor, (&mut info_ex as *mut MONITORINFOEXW).cast()).as_bool()
        } {
            let end = info_ex
                .szDevice
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(info_ex.szDevice.len());
            let device = String::from_utf16_lossy(&info_ex.szDevice[..end]);
            let mon_rect = (
                info_ex.monitorInfo.rcMonitor.left,
                info_ex.monitorInfo.rcMonitor.top,
                info_ex.monitorInfo.rcMonitor.right,
                info_ex.monitorInfo.rcMonitor.bottom,
            );
            let work = (
                info_ex.monitorInfo.rcWork.left,
                info_ex.monitorInfo.rcWork.top,
                info_ex.monitorInfo.rcWork.right,
                info_ex.monitorInfo.rcWork.bottom,
            );
            (super::format_monitor_key(&device, mon_rect), work)
        } else {
            (
                super::format_monitor_key("", (0, 0, 1920, 1080)),
                (0, 0, 1920, 1080),
            )
        };

        let mut dpi_x = 0u32;
        let mut dpi_y = 0u32;
        let dpi = if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }
            .is_ok()
            && dpi_x >= 96
        {
            dpi_x
        } else {
            fallback_hwnd
                .map(|h| unsafe { GetDpiForWindow(h) })
                .unwrap_or(96)
                .max(96)
        };

        (monitor_key, work_area, dpi)
    }

    fn point_monitor_info_and_dpi(
        pt: POINT,
        fallback_hwnd: Option<HWND>,
    ) -> (String, (i32, i32, i32, i32), u32) {
        let monitor = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
        monitor_info_and_dpi(monitor, fallback_hwnd)
    }

    fn cursor_monitor_info_and_dpi(
        fallback_hwnd: Option<HWND>,
    ) -> (String, (i32, i32, i32, i32), u32) {
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        point_monitor_info_and_dpi(pt, fallback_hwnd)
    }

    fn window_monitor_info_and_dpi(hwnd: HWND) -> (String, (i32, i32, i32, i32), u32) {
        let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        monitor_info_and_dpi(monitor, Some(hwnd))
    }

    pub fn cursor_monitor_work_area() -> (i32, i32, i32, i32) {
        cursor_monitor_info_and_dpi(None).1
    }

    fn window_monitor_work_area(hwnd: HWND) -> (i32, i32, i32, i32) {
        window_monitor_info_and_dpi(hwnd).1
    }

    fn show_fatal_error_dialog(owner: Option<HWND>, is_zh: bool, err: &anyhow::Error) {
        let title = if is_zh {
            "Lumen 启动失败"
        } else {
            "Lumen Startup Error"
        };
        let body = if is_zh {
            format!(
                "无法初始化 Microsoft Edge WebView2 运行时，Lumen 无法启动。\n\n请安装 Evergreen WebView2 Runtime 后重试：\nhttps://developer.microsoft.com/microsoft-edge/webview2/\n\n详细信息：{err}"
            )
        } else {
            format!(
                "Lumen failed to initialize the Microsoft Edge WebView2 runtime.\n\nPlease install the Evergreen WebView2 Runtime and try again:\nhttps://developer.microsoft.com/microsoft-edge/webview2/\n\nDetails: {err}"
            )
        };
        let title_h = HSTRING::from(title);
        let body_h = HSTRING::from(body);
        unsafe {
            let _ = MessageBoxW(owner, &body_h, &title_h, MB_OK | MB_ICONERROR);
        }
    }

    pub fn is_dark_mode_enabled() -> bool {
        let mut value: u32 = 1;
        let mut size = std::mem::size_of::<u32>() as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                w!("AppsUseLightTheme"),
                RRF_RT_REG_DWORD,
                None,
                Some((&mut value as *mut u32).cast()),
                Some(&mut size),
            )
        };
        status == ERROR_SUCCESS && value == 0
    }

    fn detect_user_locale() -> String {
        let mut buf = [0u16; 85];
        let len = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
        if len > 1 {
            String::from_utf16_lossy(&buf[..(len as usize - 1)])
        } else {
            "en-US".to_string()
        }
    }

    fn apply_window_theme_and_corners(hwnd: HWND, dark_mode: bool) -> bool {
        super::apply_dwm_window_theme_and_backdrop(hwnd, dark_mode, DWMSBT_TRANSIENTWINDOW)
    }

    fn apply_window_corners_and_dark_mode(hwnd: HWND, dark_mode: bool) {
        let corner = DWMWCP_ROUND;
        let dark_val: i32 = i32::from(dark_mode);
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
                std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
            );
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&dark_val as *const i32).cast(),
                std::mem::size_of::<i32>() as u32,
            );
        }
    }

    fn post_wakeup(hwnd_raw: isize, msg: u32) {
        if hwnd_raw == 0 {
            return;
        }
        let target = HWND(hwnd_raw as *mut core::ffi::c_void);
        unsafe {
            let _ = PostMessageW(Some(target), msg, WPARAM(0), LPARAM(0));
        }
    }

    fn post_engine_event(pending: &Arc<AtomicBool>, hwnd_raw: isize) {
        if hwnd_raw == 0 {
            return;
        }
        if pending
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            post_wakeup(hwnd_raw, WM_APP_ENGINE_EVENT);
        }
    }

    fn foreground_app_name() -> Option<String> {
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.0.is_null() {
            return None;
        }
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid != 0
            && let Ok(handle) =
                unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
        {
            let _guard = HandleGuard(handle);
            let mut buf = [0u16; 512];
            let mut size = buf.len() as u32;
            if unsafe {
                QueryFullProcessImageNameW(
                    handle,
                    PROCESS_NAME_FORMAT(0),
                    PWSTR(buf.as_mut_ptr()),
                    &mut size,
                )
            }
            .is_ok()
            {
                let exe_path = String::from_utf16_lossy(&buf[..size as usize]);
                if let Some(stem) = Path::new(&exe_path)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                {
                    return Some(stem.to_string());
                }
            }
        }
        let len = unsafe { GetWindowTextLengthW(hwnd) };
        if len <= 0 {
            return None;
        }
        let mut buf = vec![0u16; len as usize + 1];
        let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
        if copied <= 0 {
            return None;
        }
        let title = String::from_utf16_lossy(&buf[..copied as usize]);
        let trimmed = title.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_string())
    }

    fn keyboard_input(vk: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        }
    }

    fn wait_for_foreground_hwnd(target: HWND) -> bool {
        unsafe {
            let _ = SetForegroundWindow(target);
        }
        let target_root = unsafe { GetAncestor(target, GA_ROOT) };
        let expected_root = if target_root.0.is_null() {
            target
        } else {
            target_root
        };
        for _ in 0..12 {
            let fg = unsafe { GetForegroundWindow() };
            if !fg.0.is_null() {
                let fg_root = unsafe { GetAncestor(fg, GA_ROOT) };
                let actual_root = if fg_root.0.is_null() { fg } else { fg_root };
                if fg == target || actual_root == expected_root {
                    return true;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    fn release_held_modifiers() {
        let mut ups = Vec::new();
        for vk in [
            VK_LSHIFT,
            VK_RSHIFT,
            VK_SHIFT,
            VK_LMENU,
            VK_RMENU,
            VK_MENU,
            VK_LCONTROL,
            VK_RCONTROL,
            VK_CONTROL,
            VK_LWIN,
            VK_RWIN,
        ] {
            if unsafe { GetAsyncKeyState(i32::from(vk.0)) } < 0 {
                ups.push(keyboard_input(vk, KEYEVENTF_KEYUP));
            }
        }
        if !ups.is_empty() {
            unsafe {
                let _ = SendInput(&ups, std::mem::size_of::<INPUT>() as i32);
            }
        }
    }

    fn send_ctrl_v() {
        release_held_modifiers();
        let inputs = [
            keyboard_input(VK_CONTROL, KEYBD_EVENT_FLAGS(0)),
            keyboard_input(VK_V, KEYBD_EVENT_FLAGS(0)),
            keyboard_input(VK_V, KEYEVENTF_KEYUP),
            keyboard_input(VK_CONTROL, KEYEVENTF_KEYUP),
        ];
        unsafe {
            let _ = SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
        }
    }

    static LAST_EXTERNAL_HWND: AtomicIsize = AtomicIsize::new(0);

    fn hwnd_class_name(hwnd: HWND) -> String {
        let mut buf = [0u16; 128];
        let len = unsafe { GetClassNameW(hwnd, &mut buf) };
        if len <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..len as usize])
    }

    unsafe extern "system" fn foreground_win_event_proc(
        _hook: HWINEVENTHOOK,
        event: u32,
        hwnd: HWND,
        id_object: i32,
        _id_child: i32,
        _id_event_thread: u32,
        _dwms_event_time: u32,
    ) {
        if event != EVENT_SYSTEM_FOREGROUND
            || id_object != OBJID_WINDOW.0
            || hwnd.0.is_null()
            || !unsafe { IsWindow(Some(hwnd)).as_bool() }
        {
            return;
        }
        let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
        let target = if root.0.is_null() { hwnd } else { root };
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(target, Some(&mut pid));
        }
        if pid == 0 || pid == std::process::id() {
            return;
        }
        let class_name = hwnd_class_name(target);
        if super::is_ignored_shell_window_class(&class_name) {
            return;
        }
        LAST_EXTERNAL_HWND.store(target.0 as isize, Ordering::Release);
    }

    struct ShellRuntime {
        hwnd: Cell<isize>,
        floating_hwnd: Cell<isize>,
        floating_owner_hwnd: Cell<isize>,
        floating_showing: Cell<bool>,
        win_event_hook: Cell<isize>,
        quicklook_hook: RefCell<QuickLookHook>,
        core: RefCell<HostCore>,
        main_webview: RefCell<Option<WebViewHost>>,
        floating_webview: RefCell<Option<WebViewHost>>,
        settings_window: SettingsWindow,
        agent_window: AgentWindow,
        agent_rx: Receiver<AgentUiMsg>,
        agent_tx: Sender<AgentUiMsg>,
        tray: RefCell<TrayController>,
        hotkey: RefCell<Option<HotKeyRegistration>>,
        window_controller: RefCell<WindowController>,
        inbound_rx: Receiver<UiToHost>,
        inbound_tx: Sender<UiToHost>,
        preview_rx: Receiver<PreviewWorkerMsg>,
        preview_tx: Sender<PreviewWorkerMsg>,
        search_rx: Receiver<SearchWorkerEvent>,
        search_tx: Sender<SearchWorkerEvent>,
        pending_search: Arc<(Mutex<Option<AsyncSearchJob>>, Condvar)>,
        pending_preview_render: Arc<(Mutex<Option<PreviewRenderJob>>, Condvar)>,
        ai_rx: Receiver<AiStreamMsg>,
        ai_tx: Sender<AiStreamMsg>,
        script_rx: Receiver<(ScriptMode, ScriptOutputView)>,
        script_tx: Sender<(ScriptMode, ScriptOutputView)>,
        aux_rx: Receiver<AuxHostEvent>,
        aux_tx: Sender<AuxHostEvent>,
        bookmarks_refreshing: Cell<bool>,
        currency_refreshing: Cell<bool>,
        gemma_warming: Cell<bool>,
        volumes_refreshing: Cell<bool>,
        settings_probes_refreshing: Cell<bool>,
        engine_event_pending: Arc<AtomicBool>,
        last_engine_indexing: Cell<bool>,
        last_bookmarks_refresh: Cell<Option<Instant>>,
        last_inactive_hide_at: Cell<Option<Instant>>,
        last_active_hotkey: Cell<Option<HotKeyConfig>>,
        user_data_dir: PathBuf,
        dragging_panel: Cell<bool>,
        dragging_file: Cell<bool>,
        repositioning_panel: Cell<bool>,
        main_backdrop_active: Cell<bool>,
        shutting_down: Cell<bool>,
        quitting: Cell<bool>,
        shutdown_flag: Arc<AtomicBool>,
    }

    impl ShellRuntime {
        fn main_hwnd(&self) -> Option<HWND> {
            let raw = self.hwnd.get();
            (raw != 0).then_some(HWND(raw as *mut core::ffi::c_void))
        }

        fn floating_hwnd(&self) -> Option<HWND> {
            let raw = self.floating_hwnd.get();
            (raw != 0).then_some(HWND(raw as *mut core::ffi::c_void))
        }

        fn register_hotkey(self: &Rc<Self>, config: HotKeyConfig) {
            let Some(hwnd) = self.main_hwnd() else {
                return;
            };
            let prev_cfg = self.last_active_hotkey.get();
            // Drop previous registration before attempting the new shortcut.
            *self.hotkey.borrow_mut() = None;
            let reg = HotKeyRegistration::register(Some(hwnd), HOTKEY_ID, config);
            let mut status = reg.status().clone();
            if !status.active {
                if self.core.borrow().is_zh()
                    && let Some(raw) = status.conflict.as_deref()
                {
                    let zh_msg = if raw.contains("already registered") {
                        format!(
                            "{} 已被其他程序或远程桌面占用，请更换快捷键（如 Ctrl+Space）",
                            status.shortcut
                        )
                    } else {
                        format!("注册快捷键 {} 失败：{raw}", status.shortcut)
                    };
                    status.conflict = Some(zh_msg);
                }

                if let Some(prev) = prev_cfg
                    && prev != config
                {
                    drop(reg);
                    let prev_reg = HotKeyRegistration::register(Some(hwnd), HOTKEY_ID, prev);
                    if prev_reg.status().active {
                        let prev_status = prev_reg.status().clone();
                        *self.hotkey.borrow_mut() = Some(prev_reg);
                        self.last_active_hotkey.set(Some(prev));
                        let conflict = status.conflict.unwrap_or_else(|| {
                            if self.core.borrow().is_zh() {
                                format!("注册快捷键 {} 失败", config.format_shortcut())
                            } else {
                                format!("Failed to register {}", config.format_shortcut())
                            }
                        });
                        let toast = if self.core.borrow().is_zh() {
                            format!("{conflict}，已恢复为 {}", prev.format_shortcut())
                        } else {
                            format!("{conflict} — reverted to {}", prev.format_shortcut())
                        };
                        self.core
                            .borrow_mut()
                            .set_settings_window_visible(self.settings_window.is_visible());
                        let effects = self.core.borrow_mut().handle_hotkey_rebind_failed(
                            prev,
                            prev_status,
                            toast,
                        );
                        self.execute_effects_without_rebind(effects);
                        return;
                    }
                    *self.hotkey.borrow_mut() = Some(prev_reg);
                } else {
                    *self.hotkey.borrow_mut() = Some(reg);
                }
            } else {
                *self.hotkey.borrow_mut() = Some(reg);
                self.last_active_hotkey.set(Some(config));
            }
            self.core.borrow_mut().set_hotkey_status(status.clone());
            if let Some(conflict) = status.conflict {
                self.send_toast(conflict, true);
            }
            let state_msg = self.core.borrow().state_update_message();
            self.send_to_ui(state_msg);
            self.push_settings_snapshot();
        }

        fn execute_effects_without_rebind(self: &Rc<Self>, effects: Vec<HostEffect>) {
            for effect in effects {
                if !matches!(effect, HostEffect::RebindHotKey(_)) {
                    self.execute_effects(vec![effect]);
                }
            }
        }

        fn send_to_ui(&self, msg: HostToUi) {
            if matches!(msg, HostToUi::Toast { .. }) {
                self.settings_window.send_to_ui(&msg);
            }
            if matches!(msg, HostToUi::FloatingPreviewUpdate { .. }) {
                if let Some(wv) = self.floating_webview.borrow().as_ref() {
                    let _ = wv.post_message(&msg);
                }
                return;
            }
            if let Some(wv) = self.main_webview.borrow().as_ref() {
                let _ = wv.post_message(&msg);
            }
        }

        fn send_toast(&self, message: impl Into<String>, is_error: bool) {
            self.send_to_ui(HostToUi::Toast {
                message: message.into(),
                is_error,
            });
        }

        fn push_settings_snapshot(&self) {
            if self.settings_window.is_visible()
                && let Ok(core) = self.core.try_borrow()
            {
                let snap = core.settings_snapshot();
                self.settings_window
                    .send_to_ui(&HostToUi::SettingsSnapshot(Box::new(snap)));
            }
        }

        fn open_agent_window(
            &self,
            select_session_id: Option<&str>,
            initial_prompt: Option<String>,
        ) {
            self.hide_panel();
            let (dark_mode, is_zh, locale, registry, ws) = {
                let mut core = self.core.borrow_mut();
                if let Some(sid) = select_session_id {
                    core.pending_agent_session_id = Some(sid.to_string());
                }
                (
                    core.effective_dark_mode(),
                    core.is_zh(),
                    core.locale().to_string(),
                    core.preview_registry(),
                    core.scope_stack
                        .last()
                        .map(|s| s.path.clone())
                        .or_else(|| {
                            lumen::agent::policy::user_home_dir()
                                .map(|p| p.to_string_lossy().into_owned())
                        })
                        .unwrap_or_default(),
                )
            };
            self.agent_window
                .set_title(crate::i18n::t(&locale, "agent.window_title"));
            match self.agent_window.show(
                self.main_hwnd(),
                &self.user_data_dir,
                registry,
                self.inbound_tx.clone(),
                WM_APP_WEB_MESSAGE,
                dark_mode,
            ) {
                Ok(()) => {
                    self.agent_window.send_to_ui(&HostToUi::AgentInitState {
                        dark_mode,
                        locale,
                        workspace_dir: ws.clone(),
                        select_session_id: select_session_id.map(str::to_string),
                    });
                    if let Some(prompt) = initial_prompt
                        && !prompt.trim().is_empty()
                    {
                        self.start_agent_workspace_run(None, prompt, Some(ws), None);
                    }
                }
                Err(err) => {
                    let msg = if is_zh {
                        format!("打开 AI 窗口失败：{err}")
                    } else {
                        format!("Failed to open AI window: {err}")
                    };
                    self.send_toast(msg, true);
                }
            }
        }

        fn start_agent_workspace_run(
            &self,
            session_id: Option<String>,
            prompt: String,
            workspace_dir: Option<String>,
            active_skill: Option<String>,
        ) {
            let (rt_res, provider_opt, locale, approval_policy, thinking_level) = {
                let mut core = self.core.borrow_mut();
                (
                    core.ensure_agent_runtime(),
                    core.active_agent_provider(),
                    core.locale().to_string(),
                    crate::settings::parse_agent_approval_policy(
                        &core.settings.agent_approval_policy,
                    ),
                    crate::settings::parse_agent_thinking_level(
                        &core.settings.agent_thinking_level,
                    ),
                )
            };
            let Some(provider) = provider_opt else {
                let err_json = serde_json::json!({
                    "type": "error",
                    "run_id": "",
                    "code": "no_provider",
                    "message": crate::i18n::t(&locale, "agent.configure_provider_hint"),
                })
                .to_string();
                self.agent_window.send_to_ui(&HostToUi::AgentEvent {
                    event_json: err_json,
                });
                return;
            };
            let Ok(rt) = rt_res else {
                return;
            };
            let req = lumen::agent::types::RunRequest {
                session_id,
                prompt,
                mode: lumen::agent::types::AgentRunMode::WorkspaceAgent,
                approval_policy,
                thinking_level,
                workspace_dir: workspace_dir.map(PathBuf::from),
                provider,
                context: lumen::agent::types::ContextAttachment {
                    active_skill,
                    ..Default::default()
                },
                max_steps: None,
                locale: Some(locale),
            };
            let tx = self.agent_tx.clone();
            let hwnd_raw = self.hwnd.get();
            if let Err(err) = rt.start_run(req, move |ev| {
                if let Ok(json) = serde_json::to_string(&ev) {
                    let _ = tx.send(AgentUiMsg::ForwardEvent(json));
                    post_wakeup(hwnd_raw, WM_APP_AGENT_EVENT);
                }
            }) {
                let err_json = serde_json::json!({
                    "type": "error",
                    "run_id": "",
                    "code": "start_failed",
                    "message": err.to_string(),
                })
                .to_string();
                self.agent_window.send_to_ui(&HostToUi::AgentEvent {
                    event_json: err_json,
                });
            }
        }

        fn open_settings_window(&self, tab: Option<&str>) {
            self.hide_panel();
            let (dark_mode, is_zh, locale, registry) = {
                let core = self.core.borrow();
                (
                    core.effective_dark_mode(),
                    core.is_zh(),
                    core.locale().to_string(),
                    core.preview_registry(),
                )
            };
            self.settings_window
                .set_title(settings_window_title_for_locale(&locale));
            match self.settings_window.show(
                self.main_hwnd(),
                &self.user_data_dir,
                registry,
                self.inbound_tx.clone(),
                WM_APP_WEB_MESSAGE,
                dark_mode,
                tab,
            ) {
                Ok(()) => {
                    {
                        let mut core = self.core.borrow_mut();
                        core.set_settings_window_visible(true);
                        core.set_settings_backdrop_active(
                            self.settings_window.is_backdrop_active(),
                        );
                    }
                    let snap = self.core.borrow().settings_snapshot();
                    self.settings_window
                        .send_to_ui(&HostToUi::SettingsSnapshot(Box::new(snap)));
                    self.spawn_refresh_settings_probes();
                }
                Err(err) => {
                    let msg = if is_zh {
                        format!("打开设置窗口失败：{err}")
                    } else {
                        format!("Failed to open Settings: {err}")
                    };
                    self.send_toast(msg, true);
                }
            }
        }

        fn reposition_and_resize_main(&self) {
            let Some(hwnd) = self.main_hwnd() else {
                return;
            };
            let logical = self.core.borrow().current_logical_size();
            let (monitor_key, work, dpi) = cursor_monitor_info_and_dpi(Some(hwnd));
            let saved_pos = self.core.borrow().saved_panel_position(&monitor_key);
            let (x, y, w, h) = compute_restored_panel_rect(work, saved_pos, logical, dpi);
            let _reposition_guard = CellFlagGuard::enter(&self.repositioning_panel);
            unsafe {
                let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            drop(_reposition_guard);
            if let Some(wv) = self.main_webview.borrow().as_ref() {
                let _ = wv.resize(w, h);
            }
        }

        fn resize_main_only(&self) {
            let Some(hwnd) = self.main_hwnd() else {
                return;
            };
            let logical = self.core.borrow().current_logical_size();
            let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
            let work = window_monitor_work_area(hwnd);
            let mut cur = RECT::default();
            let current_rect = unsafe { GetWindowRect(hwnd, &mut cur).is_ok() }.then_some((
                cur.left,
                cur.top,
                (cur.right - cur.left).max(1),
            ));
            let (x, y, phys_w, phys_h) =
                compute_resized_window_rect(work, current_rect, logical, dpi);
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    x,
                    y,
                    phys_w,
                    phys_h,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            if let Some(wv) = self.main_webview.borrow().as_ref() {
                let _ = wv.resize(phys_w, phys_h);
            }
        }

        fn start_panel_drag(self: &Rc<Self>) {
            let Some(hwnd) = self.main_hwnd() else {
                return;
            };
            {
                let _drag_guard = CellFlagGuard::enter(&self.dragging_panel);
                unsafe {
                    let _ = ReleaseCapture();
                    let _ = SendMessageW(
                        hwnd,
                        WM_NCLBUTTONDOWN,
                        Some(WPARAM(HTCAPTION as usize)),
                        Some(LPARAM(0)),
                    );
                }
            }
            let mut rect = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut rect).is_ok() } {
                let center = POINT {
                    x: (rect.left + rect.right) / 2,
                    y: (rect.top + rect.bottom) / 2,
                };
                let (monitor_key, _work, _dpi) = point_monitor_info_and_dpi(center, Some(hwnd));
                let effects =
                    self.core
                        .borrow_mut()
                        .save_panel_position(&monitor_key, rect.left, rect.top);
                self.execute_effects(effects);
            }
        }

        fn reset_panel_position(self: &Rc<Self>) {
            let Some(hwnd) = self.main_hwnd() else {
                return;
            };
            let (monitor_key, work, dpi) = window_monitor_info_and_dpi(hwnd);
            let effects = self.core.borrow_mut().clear_panel_position(&monitor_key);
            let logical = self.core.borrow().current_logical_size();
            let (x, y, w, h) = compute_panel_window_rect(work, logical, dpi);
            {
                let _reposition_guard = CellFlagGuard::enter(&self.repositioning_panel);
                unsafe {
                    let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
                }
            }
            if let Some(wv) = self.main_webview.borrow().as_ref() {
                let _ = wv.resize(w, h);
            }
            self.execute_effects(effects);
        }

        fn start_file_drag(self: &Rc<Self>, path: &Path) {
            let clean_path = match crate::drag_drop::validate_draggable_local_file(path) {
                Ok(p) => p,
                Err(err) => {
                    self.send_toast(err.to_string(), true);
                    return;
                }
            };
            let drag_result = {
                let _drag_guard = CellFlagGuard::enter(&self.dragging_file);
                crate::drag_drop::start_native_file_drag(&clean_path)
            };
            match drag_result {
                Ok(true) => self.hide_panel(),
                Ok(false) => {}
                Err(err) => self.send_toast(err.to_string(), true),
            }
        }

        fn is_main_or_floating_family(&self, candidate: HWND) -> bool {
            if candidate.0.is_null() {
                return false;
            }
            let root = unsafe { GetAncestor(candidate, GA_ROOT) };
            let target = if root.0.is_null() { candidate } else { root };
            for own in [self.main_hwnd(), self.floating_hwnd()]
                .into_iter()
                .flatten()
            {
                if candidate == own || target == own || unsafe { IsChild(own, candidate).as_bool() }
                {
                    return true;
                }
            }
            false
        }

        fn is_own_window(&self, hwnd: HWND) -> bool {
            !hwnd.0.is_null()
                && (Some(hwnd) == self.main_hwnd()
                    || Some(hwnd) == self.floating_hwnd()
                    || Some(hwnd) == self.settings_window.hwnd())
        }

        fn is_usable_external_root(&self, root: HWND, check_toolwindow: bool) -> bool {
            if root.0.is_null()
                || self.is_own_window(root)
                || !unsafe { IsWindow(Some(root)).as_bool() }
                || !unsafe { IsWindowVisible(root).as_bool() }
                || unsafe { IsIconic(root).as_bool() }
            {
                return false;
            }
            let mut pid = 0u32;
            unsafe {
                GetWindowThreadProcessId(root, Some(&mut pid));
            }
            if pid == 0 || pid == std::process::id() {
                return false;
            }
            let class_name = hwnd_class_name(root);
            if super::is_ignored_shell_window_class(&class_name) {
                return false;
            }
            if check_toolwindow && class_name != "#32770" {
                let ex_style = unsafe { GetWindowLongW(root, GWL_EXSTYLE) } as u32;
                if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
                    return false;
                }
            }
            true
        }

        fn resolve_target_foreground_hwnd(&self) -> isize {
            let fg = unsafe { GetForegroundWindow() };
            if !fg.0.is_null() {
                let root = unsafe { GetAncestor(fg, GA_ROOT) };
                let target = if root.0.is_null() { fg } else { root };
                if self.is_usable_external_root(target, false) {
                    LAST_EXTERNAL_HWND.store(target.0 as isize, Ordering::Release);
                    return target.0 as isize;
                }
            }

            let tracked_raw = LAST_EXTERNAL_HWND.load(Ordering::Acquire);
            if tracked_raw != 0 {
                let tracked = HWND(tracked_raw as *mut core::ffi::c_void);
                let root = unsafe { GetAncestor(tracked, GA_ROOT) };
                let target = if root.0.is_null() { tracked } else { root };
                if self.is_usable_external_root(target, false) {
                    return target.0 as isize;
                }
            }

            let mut cur = match unsafe { GetTopWindow(None) } {
                Ok(hwnd) => hwnd,
                Err(_) => return 0,
            };
            for _ in 0..64 {
                if cur.0.is_null() {
                    break;
                }
                if self.is_usable_external_root(cur, true) {
                    return cur.0 as isize;
                }
                cur = match unsafe { GetWindow(cur, GW_HWNDNEXT) } {
                    Ok(next) => next,
                    Err(_) => break,
                };
            }
            0
        }

        fn show_panel(self: &Rc<Self>) {
            let Some(hwnd) = self.main_hwnd() else {
                return;
            };
            let prev_isize = self.resolve_target_foreground_hwnd();

            let (selection_enabled, tracker_handle, fresh_clip) = {
                let core = self.core.borrow();
                (
                    core.settings().selection_enabled,
                    core.clipboard_tracker_handle(),
                    core.read_fresh_clipboard_text(read_clipboard_text_if_safe),
                )
            };
            let adapter = Win32SelectionAdapter::with_clipboard_tracker(tracker_handle);
            let captured = capture_context_with_fallback(
                &adapter,
                prev_isize,
                fresh_clip.as_deref(),
                selection_enabled,
            );

            let effects = self
                .core
                .borrow_mut()
                .prepare_for_show_with_context(prev_isize, captured);
            self.reposition_and_resize_main();
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
            }
            self.execute_effects(effects);
            if let Some(wv) = self.main_webview.borrow().as_ref() {
                let _ = wv.set_visible(true);
                let _ = wv.focus();
            }

            if self.core.borrow().settings().bookmarks_enabled
                && self
                    .last_bookmarks_refresh
                    .get()
                    .is_none_or(|t| t.elapsed() >= Duration::from_secs(30))
            {
                self.spawn_bookmarks_refresh();
            }
            if self.core.borrow().currency_needs_auto_refresh() {
                self.spawn_currency_refresh(false);
            }
        }

        fn hide_panel(&self) {
            let state_msg = self.core.try_borrow_mut().ok().map(|mut core| {
                core.dismiss_transient_state();
                core.state_update_message()
            });
            self.hide_floating_preview(false);
            if let Some(hwnd) = self.main_hwnd() {
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            }
            if let Some(msg) = state_msg {
                self.send_to_ui(msg);
            }
        }

        fn toggle_panel(self: &Rc<Self>) {
            let Some(hwnd) = self.main_hwnd() else {
                return;
            };
            if unsafe { IsWindowVisible(hwnd).as_bool() } {
                self.hide_panel();
            } else {
                self.show_panel();
            }
        }

        fn handle_clipboard_update(&self) {
            let seq = unsafe { GetClipboardSequenceNumber() };
            if last_internal_clipboard_seq() == Some(seq) {
                if let Ok(mut core) = self.core.try_borrow_mut() {
                    core.mark_clipboard_self_write(seq, false);
                }
                return;
            }
            let sensitive = is_current_clipboard_sensitive();
            let Ok(enabled) = self
                .core
                .try_borrow()
                .map(|core| core.settings().clipboard_enabled)
            else {
                return;
            };
            let payload = if !sensitive && enabled {
                capture_clipboard_payload_if_safe()
            } else {
                None
            };
            let source_app = if payload.is_some() {
                foreground_app_name()
            } else {
                None
            };
            let Ok(mut core) = self.core.try_borrow_mut() else {
                return;
            };
            match payload {
                Some(CapturedClipboardPayload::Text(text)) => {
                    core.record_system_clipboard_change(seq, sensitive, Some(text), source_app);
                }
                Some(CapturedClipboardPayload::Image {
                    png_bytes,
                    thumbnail_data_uri,
                }) => {
                    core.record_system_clipboard_image(
                        seq,
                        sensitive,
                        png_bytes,
                        thumbnail_data_uri,
                        source_app,
                    );
                }
                Some(CapturedClipboardPayload::Files(paths)) => {
                    core.record_system_clipboard_files(seq, sensitive, paths, source_app);
                }
                None => {
                    core.record_system_clipboard_change(seq, sensitive, None, None);
                }
            }
            drop(core);
            self.push_settings_snapshot();
        }

        fn sync_quicklook_hook(&self, enabled: bool) {
            if enabled {
                if self.quicklook_hook.borrow().is_installed() {
                    return;
                }
                let target_raw = self.hwnd.get();
                if target_raw == 0 {
                    return;
                }
                if let Err(err) = self
                    .quicklook_hook
                    .borrow_mut()
                    .install(target_raw, WM_APP_QUICKLOOK_TRIGGER)
                {
                    let is_zh = self.core.borrow().is_zh();
                    let msg = if is_zh {
                        format!("启用资源管理器空格快速预览失败：{err}")
                    } else {
                        format!("Failed to enable Explorer Quick Look hook: {err}")
                    };
                    if self.main_webview.borrow().is_some() {
                        self.send_toast(msg, true);
                    }
                }
            } else {
                self.quicklook_hook.borrow_mut().uninstall();
            }
        }

        fn show_floating_preview(self: &Rc<Self>, state: PreviewUiState) {
            struct ResetShowing<'a>(&'a Cell<bool>);
            impl Drop for ResetShowing<'_> {
                fn drop(&mut self) {
                    self.0.set(false);
                }
            }
            self.floating_showing.set(true);
            let _reset_showing = ResetShowing(&self.floating_showing);

            let (is_zh, from_explorer) = {
                let core = self.core.borrow();
                (core.is_zh(), core.floating_preview_from_explorer())
            };
            if !from_explorer {
                self.floating_owner_hwnd.set(0);
            }
            let Some(floating_hwnd) = self.ensure_floating_window() else {
                set_quicklook_floating_preview_state(0, false);
                let msg = if is_zh {
                    "无法打开悬浮预览窗口"
                } else {
                    "Failed to open floating preview window"
                };
                self.send_toast(msg, true);
                return;
            };
            set_quicklook_floating_preview_state(floating_hwnd.0 as isize, from_explorer);
            let title = if is_zh {
                FLOATING_WINDOW_TITLE_ZH
            } else {
                FLOATING_WINDOW_TITLE
            };
            unsafe {
                let _ = SetWindowTextW(floating_hwnd, title);
            }

            let owner_hwnd = if from_explorer {
                let raw = self.floating_owner_hwnd.get();
                (raw != 0)
                    .then_some(HWND(raw as *mut core::ffi::c_void))
                    .filter(|h| unsafe { IsWindow(Some(*h)).as_bool() })
            } else {
                None
            };
            let anchor = owner_hwnd
                .or_else(|| self.main_hwnd())
                .unwrap_or(floating_hwnd);
            let dpi = unsafe { GetDpiForWindow(anchor) }.max(96);
            let (logical_w, logical_h) = match &state {
                PreviewUiState::Ready(payload) if payload.format.eq_ignore_ascii_case("pdf") => {
                    (880, (payload.viewport_height + 44).clamp(520, 780))
                }
                PreviewUiState::Ready(payload) => {
                    (820, (payload.viewport_height + 44).clamp(360, 760))
                }
                _ => (820, 480),
            };
            let work = window_monitor_work_area(anchor);
            let (x, y, w, h) = compute_panel_window_rect(work, (logical_w, logical_h), dpi);
            let was_visible = unsafe { IsWindowVisible(floating_hwnd).as_bool() };
            unsafe {
                let flags = if was_visible {
                    SWP_NOZORDER | SWP_NOACTIVATE
                } else {
                    SWP_SHOWWINDOW | SWP_NOACTIVATE
                };
                let insert_after = (!was_visible).then_some(HWND_TOPMOST);
                let _ = SetWindowPos(floating_hwnd, insert_after, x, y, w, h, flags);
            }

            let needs_create = self.floating_webview.borrow().is_none();
            if needs_create {
                let registry = self.core.borrow().preview_registry();
                let preview_shell_url = format!("{UI_ORIGIN}/preview.html");
                let config = WebViewConfig {
                    parent_hwnd: floating_hwnd,
                    user_data_dir: self.user_data_dir.clone(),
                    initial_url: preview_shell_url,
                    enable_web_messages: true,
                    transparent_background: false,
                    registry,
                    inbound_tx: self.inbound_tx.clone(),
                    notify_msg: WM_APP_WEB_MESSAGE,
                };
                match WebViewHost::create(config) {
                    Ok(host) => {
                        *self.floating_webview.borrow_mut() = Some(host);
                    }
                    Err(err) => {
                        set_quicklook_floating_preview_state(0, false);
                        let mut core = self.core.borrow_mut();
                        core.set_floating_preview_open(false);
                        core.set_floating_preview_from_explorer(false);
                        core.set_floating_preview_state(PreviewUiState::Hidden);
                        drop(core);
                        self.floating_owner_hwnd.set(0);
                        unsafe {
                            let _ = ShowWindow(floating_hwnd, SW_HIDE);
                        }
                        let msg = if is_zh {
                            format!("悬浮预览加载失败：{err}")
                        } else {
                            format!("Floating preview failed: {err}")
                        };
                        self.send_toast(msg, true);
                        return;
                    }
                }
            } else if let Some(wv) = self.floating_webview.borrow().as_ref() {
                let _ = wv.set_visible(true);
            }

            let mut client = RECT::default();
            unsafe {
                let _ = GetClientRect(floating_hwnd, &mut client);
            }
            if let Some(wv) = self.floating_webview.borrow().as_ref() {
                let _ = wv.resize(client.right.max(1), client.bottom.max(1));
            }
            if !was_visible {
                unsafe {
                    let _ = ShowWindow(floating_hwnd, SW_SHOW);
                    let _ = BringWindowToTop(floating_hwnd);
                    let _ = SetForegroundWindow(floating_hwnd);
                }
                if let Some(wv) = self.floating_webview.borrow().as_ref() {
                    let _ = wv.focus();
                }
            }
        }

        fn hide_floating_preview(&self, restore_focus: bool) {
            set_quicklook_floating_preview_state(0, false);
            let from_explorer = self
                .core
                .try_borrow()
                .map(|c| c.floating_preview_from_explorer())
                .unwrap_or(false);
            let owner_raw = self.floating_owner_hwnd.replace(0);
            if let Ok(mut core) = self.core.try_borrow_mut() {
                core.set_floating_preview_open(false);
                core.set_floating_preview_state(PreviewUiState::Hidden);
                core.set_floating_preview_from_explorer(false);
            }
            if let Some(wv) = self.floating_webview.borrow().as_ref() {
                let _ = wv.set_visible(false);
            }
            if let Some(floating_hwnd) = self.floating_hwnd() {
                unsafe {
                    let _ = ShowWindow(floating_hwnd, SW_HIDE);
                }
            }
            if restore_focus {
                if (from_explorer || owner_raw != 0) && owner_raw != 0 {
                    let owner = HWND(owner_raw as *mut core::ffi::c_void);
                    if unsafe { IsWindow(Some(owner)).as_bool() } {
                        unsafe {
                            let _ = SetForegroundWindow(owner);
                        }
                    }
                } else if let Some(main_hwnd) = self.main_hwnd()
                    && unsafe { IsWindowVisible(main_hwnd).as_bool() }
                {
                    unsafe {
                        let _ = SetForegroundWindow(main_hwnd);
                    }
                    if let Some(wv) = self.main_webview.borrow().as_ref() {
                        let _ = wv.focus();
                    }
                }
            }
        }

        fn ensure_floating_window(self: &Rc<Self>) -> Option<HWND> {
            if let Some(existing) = self.floating_hwnd() {
                return Some(existing);
            }
            let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None).ok()? }.into();
            let raw_ptr = Rc::as_ptr(self) as *const core::ffi::c_void;
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                    FLOATING_CLASS_NAME,
                    FLOATING_WINDOW_TITLE,
                    WS_POPUP | WS_CLIPCHILDREN | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME,
                    0,
                    0,
                    820,
                    540,
                    None,
                    None,
                    Some(hinstance),
                    Some(raw_ptr),
                )
                .ok()?
            };
            let dark_mode = self.core.borrow().effective_dark_mode();
            apply_window_corners_and_dark_mode(hwnd, dark_mode);
            self.floating_hwnd.set(hwnd.0 as isize);
            Some(hwnd)
        }

        fn schedule_async_search(&self, job: AsyncSearchJob) {
            let (lock, cvar) = &*self.pending_search;
            let mut guard = match lock.lock() {
                Ok(g) => g,
                Err(poison) => poison.into_inner(),
            };
            *guard = Some(job);
            cvar.notify_all();
        }

        fn schedule_preview_render(&self, job: PreviewRenderJob) {
            let (lock, cvar) = &*self.pending_preview_render;
            let mut guard = match lock.lock() {
                Ok(g) => g,
                Err(poison) => poison.into_inner(),
            };
            *guard = Some(job);
            cvar.notify_all();
        }

        fn normalize_cmp_key(s: &str) -> String {
            s.trim().replace('/', "\\").to_ascii_lowercase()
        }

        #[allow(clippy::too_many_arguments)]
        fn emit_semantic_hits(
            sem_hits: Vec<lumen::Hit>,
            merged_rows: &mut Vec<ResultRow>,
            seen_paths: &mut HashSet<String>,
            seen_ids: &mut HashSet<String>,
            highlight_terms: &[String],
            file_icons: &Arc<FileIconCache>,
            is_zh: bool,
            frecency: &FrecencyStore,
            now_ms: u64,
            generation: u64,
            tx: &Sender<SearchWorkerEvent>,
            hwnd_raw: isize,
        ) {
            let mut appended: Vec<(i32, usize, ResultRow)> = Vec::new();
            for (idx, hit) in sem_hits.into_iter().enumerate() {
                let cmp = Self::normalize_cmp_key(&hit.path);
                if !seen_paths.insert(cmp) {
                    continue;
                }
                let row = hit_to_row_with_options(hit, highlight_terms, file_icons, is_zh, false);
                if !seen_ids.insert(row.id.clone()) {
                    continue;
                }
                let score = apply_frecency_bonus(68, &row, Some(frecency), now_ms);
                appended.push((score, idx, row));
            }
            if !appended.is_empty() {
                appended.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
                let mut added = false;
                for (_, _, row) in appended {
                    if merged_rows.len() >= 24 {
                        break;
                    }
                    merged_rows.push(row);
                    added = true;
                }
                if added {
                    let _ = tx.send(SearchWorkerEvent::ResultsReady {
                        generation,
                        rows: merged_rows.clone(),
                    });
                    post_wakeup(hwnd_raw, WM_APP_SEARCH_EVENT);
                }
            }
        }

        fn spawn_search_worker(&self) {
            let pending = Arc::clone(&self.pending_search);
            let engine = self.core.borrow().engine().clone();
            let file_icons = self.core.borrow().file_icons_handle();
            let search_gen = self.core.borrow().search_gen_handle();
            let shutdown_flag = Arc::clone(&self.shutdown_flag);
            let tx = self.search_tx.clone();
            let hwnd_raw = self.hwnd.get();

            let normalize_cmp_key = Self::normalize_cmp_key;
            let is_row_dir = |row: &ResultRow| -> bool {
                matches!(row.kind, ResultKind::QuickSwitchFolder)
                    || matches!(
                        row.category_badge.as_deref(),
                        Some("Folder") | Some("文件夹")
                    )
            };

            let _ = std::thread::Builder::new()
                .name("lumen-win-search".to_string())
                .spawn(move || {
                    loop {
                        let mut job = {
                            let (lock, cvar) = &*pending;
                            let mut guard = match lock.lock() {
                                Ok(g) => g,
                                Err(poison) => poison.into_inner(),
                            };
                            while guard.is_none() && !shutdown_flag.load(Ordering::Acquire) {
                                guard = match cvar.wait(guard) {
                                    Ok(g) => g,
                                    Err(poison) => poison.into_inner(),
                                };
                            }
                            if shutdown_flag.load(Ordering::Acquire) {
                                return;
                            }
                            match guard.take() {
                                Some(job) => job,
                                None => continue,
                            }
                        };

                        let is_stale = |gen_id: u64| -> bool {
                            shutdown_flag.load(Ordering::Acquire)
                                || search_gen.load(Ordering::Acquire) != gen_id
                        };

                        // Wait 25ms debounce (abort immediately if a newer search_gen supersedes this one).
                        {
                            let (lock, cvar) = &*pending;
                            let mut guard = match lock.lock() {
                                Ok(g) => g,
                                Err(poison) => poison.into_inner(),
                            };
                            let deadline = Instant::now() + Duration::from_millis(25);
                            while guard.is_none() && !is_stale(job.generation) {
                                let now = Instant::now();
                                if now >= deadline {
                                    break;
                                }
                                let (next_guard, _) = match cvar.wait_timeout(guard, deadline - now)
                                {
                                    Ok(res) => res,
                                    Err(poison) => poison.into_inner(),
                                };
                                guard = next_guard;
                            }
                            if is_stale(job.generation) || guard.is_some() {
                                continue;
                            }
                        }

                        // Hydrate missing icons for visible Lane 1 rows off the UI thread.
                        let mut patched_icons = Vec::new();
                        for row in job.lane1_rows.iter().take(24) {
                            if is_stale(job.generation) {
                                break;
                            }
                            if row.icon_data_uri.is_some() {
                                continue;
                            }
                            if !matches!(
                                row.kind,
                                ResultKind::File | ResultKind::QuickSwitchFolder | ResultKind::App
                            ) {
                                continue;
                            }
                            let Some(ref path) = row.path else {
                                continue;
                            };
                            if row.kind == ResultKind::App
                                && (path.starts_with("shell:") || !Path::new(path).exists())
                            {
                                continue;
                            }
                            let is_dir = is_row_dir(row);
                            let is_placeholder = row.availability.as_deref() == Some("placeholder");
                            if let Some(uri) =
                                file_icons.icon_for_path(path, is_dir, is_placeholder)
                            {
                                patched_icons.push((row.id.clone(), uri));
                            }
                        }
                        if is_stale(job.generation) {
                            continue;
                        }
                        if !patched_icons.is_empty() {
                            let _ = tx.send(SearchWorkerEvent::IconsPatched {
                                generation: job.generation,
                                icons: patched_icons,
                            });
                            post_wakeup(hwnd_raw, WM_APP_SEARCH_EVENT);
                        }

                        let Some(plan) = plan_lane2_query(
                            &job.state,
                            &job.settings,
                            job.captured_context.as_ref(),
                        ) else {
                            continue;
                        };
                        let is_zh = job.locale.to_ascii_lowercase().starts_with("zh");

                        if let Some(ref img_query) = plan.is_image_query {
                            if let Ok(hits) = engine.search_images(img_query, 24) {
                                if is_stale(job.generation) {
                                    continue;
                                }
                                let mut ranked: Vec<(i32, usize, ResultRow)> = hits
                                    .into_iter()
                                    .enumerate()
                                    .map(|(idx, hit)| {
                                        let base = score_for_hit(&hit);
                                        let row = hit_to_row_with_options(
                                            hit,
                                            &plan.highlight_terms,
                                            &file_icons,
                                            is_zh,
                                            false,
                                        );
                                        let score = apply_frecency_bonus(
                                            base,
                                            &row,
                                            Some(&job.frecency),
                                            job.now_ms,
                                        );
                                        (score, idx, row)
                                    })
                                    .collect();
                                ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
                                let rows: Vec<ResultRow> =
                                    ranked.into_iter().take(24).map(|x| x.2).collect();
                                if !is_stale(job.generation) {
                                    let _ = tx.send(SearchWorkerEvent::ResultsReady {
                                        generation: job.generation,
                                        rows,
                                    });
                                    post_wakeup(hwnd_raw, WM_APP_SEARCH_EVENT);
                                }
                            }
                            continue;
                        }

                        let mut merged_rows = std::mem::take(&mut job.lane1_rows);
                        let mut seen_paths: HashSet<String> = merged_rows
                            .iter()
                            .filter_map(|r| r.path.as_deref())
                            .map(&normalize_cmp_key)
                            .collect();
                        let mut seen_ids: HashSet<String> =
                            merged_rows.iter().map(|r| r.id.clone()).collect();
                        let mut lexical_count = merged_rows
                            .iter()
                            .filter(|r| {
                                matches!(r.kind, ResultKind::File | ResultKind::QuickSwitchFolder)
                            })
                            .count();

                        if plan.allow_text
                            && !plan.engine_query.is_empty()
                            && let Ok(text_hits) =
                                engine.search_lane_slow(&plan.engine_query, Mode::Text, 24)
                        {
                            if is_stale(job.generation) {
                                continue;
                            }
                            lexical_count += text_hits.len();
                            let mut updated_any = false;
                            let mut appended: Vec<(i32, usize, ResultRow)> = Vec::new();
                            for (idx, hit) in text_hits.into_iter().enumerate() {
                                let cmp = normalize_cmp_key(&hit.path);
                                if seen_paths.contains(&cmp) {
                                    if let Some(snippet) = hit.snippet.as_ref()
                                        && let Some(existing) = merged_rows.iter_mut().find(|r| {
                                            r.path.as_deref().map(&normalize_cmp_key).as_deref()
                                                == Some(cmp.as_str())
                                        })
                                        && existing.snippet.is_none()
                                    {
                                        existing.snippet = Some(snippet.clone());
                                        updated_any = true;
                                    }
                                    continue;
                                }
                                seen_paths.insert(cmp);
                                let base = score_for_hit(&hit);
                                let row = hit_to_row_with_options(
                                    hit,
                                    &plan.highlight_terms,
                                    &file_icons,
                                    is_zh,
                                    false,
                                );
                                if !seen_ids.insert(row.id.clone()) {
                                    continue;
                                }
                                let score = apply_frecency_bonus(
                                    base,
                                    &row,
                                    Some(&job.frecency),
                                    job.now_ms,
                                );
                                appended.push((score, idx, row));
                            }
                            if !appended.is_empty() {
                                appended.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
                                for (_, _, row) in appended {
                                    if merged_rows.len() >= 24 {
                                        break;
                                    }
                                    merged_rows.push(row);
                                    updated_any = true;
                                }
                            }
                            if updated_any && !is_stale(job.generation) {
                                let _ = tx.send(SearchWorkerEvent::ResultsReady {
                                    generation: job.generation,
                                    rows: merged_rows.clone(),
                                });
                                post_wakeup(hwnd_raw, WM_APP_SEARCH_EVENT);
                            }
                        }

                        // Try cached/warm semantic search first, then 120ms total debounce (95ms remaining)
                        // before cold/remote semantic search (supporting both Gemma and local_openai).
                        if plan.allow_semantic
                            && job.settings.gemma_semantic_enabled
                            && lexical_count < 5
                        {
                            let backend = job.settings.embedding_backend.as_str();
                            let local_url = job.settings.local_openai_url.as_str();
                            let local_model = job.settings.local_openai_model.as_str();
                            let mut handled_semantic = false;
                            if let Some(sem_hits) = engine.try_search_semantic_cached_with_config(
                                &plan.engine_query,
                                24,
                                backend,
                                local_url,
                                local_model,
                            ) {
                                handled_semantic = true;
                                if !is_stale(job.generation) {
                                    Self::emit_semantic_hits(
                                        sem_hits,
                                        &mut merged_rows,
                                        &mut seen_paths,
                                        &mut seen_ids,
                                        &plan.highlight_terms,
                                        &file_icons,
                                        is_zh,
                                        &job.frecency,
                                        job.now_ms,
                                        job.generation,
                                        &tx,
                                        hwnd_raw,
                                    );
                                }
                            }
                            let semantic_ready = if backend == "local_openai" {
                                !local_model.trim().is_empty()
                            } else {
                                engine.is_gemma_semantic_searchable()
                            };
                            if !handled_semantic && semantic_ready {
                                let abort_semantic = {
                                    let (lock, cvar) = &*pending;
                                    let mut guard = match lock.lock() {
                                        Ok(g) => g,
                                        Err(poison) => poison.into_inner(),
                                    };
                                    let deadline = Instant::now() + Duration::from_millis(95);
                                    while guard.is_none() && !is_stale(job.generation) {
                                        let now = Instant::now();
                                        if now >= deadline {
                                            break;
                                        }
                                        let (next_guard, _) =
                                            match cvar.wait_timeout(guard, deadline - now) {
                                                Ok(res) => res,
                                                Err(poison) => poison.into_inner(),
                                            };
                                        guard = next_guard;
                                    }
                                    is_stale(job.generation) || guard.is_some()
                                };
                                if abort_semantic {
                                    continue;
                                }
                                if let Ok(sem_hits) = engine.search_semantic_with_config(
                                    &plan.engine_query,
                                    24,
                                    backend,
                                    local_url,
                                    local_model,
                                ) && !is_stale(job.generation)
                                {
                                    Self::emit_semantic_hits(
                                        sem_hits,
                                        &mut merged_rows,
                                        &mut seen_paths,
                                        &mut seen_ids,
                                        &plan.highlight_terms,
                                        &file_icons,
                                        is_zh,
                                        &job.frecency,
                                        job.now_ms,
                                        job.generation,
                                        &tx,
                                        hwnd_raw,
                                    );
                                }
                            }
                        }
                    }
                });
        }

        fn spawn_preview_worker(&self) {
            let pending = Arc::clone(&self.pending_preview_render);
            let engine = self.core.borrow().engine().clone();
            let registry = self.core.borrow().preview_registry();
            let preview_gen = self.core.borrow().preview_render_gen_handle();
            let shutdown_flag = Arc::clone(&self.shutdown_flag);
            let tx = self.preview_tx.clone();
            let hwnd_raw = self.hwnd.get();

            let _ = std::thread::Builder::new()
                .name("lumen-win-preview".to_string())
                .spawn(move || {
                    loop {
                        let job = {
                            let (lock, cvar) = &*pending;
                            let mut guard = match lock.lock() {
                                Ok(g) => g,
                                Err(poison) => poison.into_inner(),
                            };
                            while guard.is_none() && !shutdown_flag.load(Ordering::Acquire) {
                                guard = match cvar.wait(guard) {
                                    Ok(g) => g,
                                    Err(poison) => poison.into_inner(),
                                };
                            }
                            if shutdown_flag.load(Ordering::Acquire) {
                                return;
                            }
                            let Some(mut candidate) = guard.take() else {
                                continue;
                            };
                            // Coalesce rapid arrow-key navigation so skipped Word/PDF files are never parsed.
                            while candidate.debounce_ms > 0
                                && !shutdown_flag.load(Ordering::Acquire)
                            {
                                let wait_dur = Duration::from_millis(candidate.debounce_ms);
                                let (next_guard, timeout_res) =
                                    match cvar.wait_timeout(guard, wait_dur) {
                                        Ok(pair) => pair,
                                        Err(poison) => poison.into_inner(),
                                    };
                                guard = next_guard;
                                if shutdown_flag.load(Ordering::Acquire) {
                                    return;
                                }
                                if let Some(newer) = guard.take() {
                                    candidate = newer;
                                    continue;
                                }
                                if timeout_res.timed_out() {
                                    break;
                                }
                            }
                            candidate
                        };

                        if shutdown_flag.load(Ordering::Acquire)
                            || preview_gen.load(Ordering::Acquire) != job.generation
                        {
                            continue;
                        }

                        // Render into a thread-local staged registry without holding the shared
                        // WebView2 resource mutex so the UI thread never blocks on disk/ZIP/DOCX work.
                        let mut staged = crate::preview::PreviewResourceRegistry::new();
                        let Some(outcome) =
                            crate::preview::render_quicklook_preview_with_options_cancellable(
                                Path::new(&job.path),
                                job.query.as_deref(),
                                &mut staged,
                                job.sheet_index,
                                job.page,
                                &job.locale,
                                Some(&engine),
                                Some((preview_gen.as_ref(), job.generation)),
                            )
                        else {
                            continue;
                        };

                        if shutdown_flag.load(Ordering::Acquire)
                            || preview_gen.load(Ordering::Acquire) != job.generation
                        {
                            continue;
                        }

                        {
                            let mut reg_guard = match registry.lock() {
                                Ok(g) => g,
                                Err(poison) => poison.into_inner(),
                            };
                            if preview_gen.load(Ordering::Acquire) != job.generation {
                                continue;
                            }
                            reg_guard.merge_from(staged);
                        }

                        let _ = tx.send(PreviewWorkerMsg::Render(PreviewRenderResultMsg {
                            generation: job.generation,
                            path: job.path,
                            floating: job.floating,
                            allow_cloud_download: job.allow_cloud_download,
                            outcome,
                        }));
                        post_wakeup(hwnd_raw, WM_APP_PREVIEW_EVENT);
                    }
                });
        }

        fn spawn_preview_hydration(
            &self,
            generation: u64,
            path: String,
            name: String,
            provider: String,
            floating: bool,
            cancel: Arc<AtomicBool>,
        ) {
            let hwnd_raw = self.hwnd.get();
            let tx = self.preview_tx.clone();
            let _ = std::thread::Builder::new()
                .name("lumen-win-hydrate".to_string())
                .spawn(move || {
                    let send_event = |event: HydrationEvent| {
                        let _ = tx.send(PreviewWorkerMsg::Hydration(PreviewHydrationMsg {
                            generation,
                            path: path.clone(),
                            name: name.clone(),
                            provider: provider.clone(),
                            floating,
                            event,
                        }));
                        post_wakeup(hwnd_raw, WM_APP_PREVIEW_EVENT);
                    };

                    let final_event = hydrate_cloud_placeholder(Path::new(&path), &cancel, |pct| {
                        send_event(HydrationEvent::Progress(pct));
                    });
                    send_event(final_event);
                });
        }

        fn spawn_ai_prompt(&self, task: AiPromptTask) {
            let AiPromptTask {
                generation,
                mode,
                text,
                target_lang,
                grounded_context,
                citations,
                rag_notice,
                provider,
                api_key,
                can_replace,
                cancel,
            } = task;
            let is_translation = matches!(
                mode.trim().to_ascii_lowercase().as_str(),
                "translation" | "translate" | "tr"
            );
            let hwnd_raw = self.hwnd.get();
            let tx = self.ai_tx.clone();

            if !is_translation {
                let (rt_res, locale, scope_dir) = {
                    let mut core = self.core.borrow_mut();
                    (
                        core.ensure_agent_runtime(),
                        core.locale().to_string(),
                        core.scope_stack.last().map(|s| PathBuf::from(&s.path)),
                    )
                };
                if let Ok(rt) = rt_res {
                    let rag_cites: Vec<lumen::rag::RagCitation> = citations
                        .iter()
                        .map(|c| lumen::rag::RagCitation {
                            index: c.index,
                            path: c.path.clone(),
                            name: c.name.clone(),
                            pdf_page: c.pdf_page,
                            excerpt: c.excerpt.clone(),
                            matched_by: "rag".to_string(),
                        })
                        .collect();
                    let (approval_policy, thinking_level) = {
                        let core = self.core.borrow();
                        (
                            crate::settings::parse_agent_approval_policy(
                                &core.settings.agent_approval_policy,
                            ),
                            crate::settings::parse_agent_thinking_level(
                                &core.settings.agent_thinking_level,
                            ),
                        )
                    };
                    let req = lumen::agent::types::RunRequest {
                        session_id: None,
                        prompt: text.clone(),
                        mode: lumen::agent::types::AgentRunMode::LauncherQuick,
                        approval_policy,
                        thinking_level,
                        workspace_dir: scope_dir.clone(),
                        provider: lumen::agent::types::AgentProviderConfig {
                            id: provider.id.clone(),
                            name: provider.name.clone(),
                            base_url: provider.base_url.clone(),
                            model: provider.model.clone(),
                            api_key: api_key.clone(),
                            api_format: crate::settings::parse_provider_api_format(
                                &provider.api_format,
                            ),
                        },
                        context: lumen::agent::types::ContextAttachment {
                            scope_dir,
                            rag_citations: rag_cites,
                            grounded_context,
                            ..Default::default()
                        },
                        max_steps: None,
                        locale: Some(locale),
                    };
                    let agent_tx = self.agent_tx.clone();
                    let escalated = Arc::new(AtomicBool::new(false));
                    let escalated_cb = Arc::clone(&escalated);
                    let output_buf = Arc::new(Mutex::new(String::new()));
                    let cites_buf = Arc::new(Mutex::new(citations.clone()));
                    let p_name = provider.name.clone();
                    let p_model = provider.model.clone();
                    let src_text = text.clone();
                    let t_lang = target_lang.clone();
                    let r_notice = rag_notice.clone();
                    let m_clone = mode.clone();

                    let _ = tx.send(AiStreamMsg {
                        generation,
                        state: TranslationStateView {
                            mode: m_clone.clone(),
                            status: "streaming".to_string(),
                            source_text: src_text.clone(),
                            target_lang: t_lang.clone(),
                            output: String::new(),
                            error: None,
                            provider_name: Some(p_name.clone()),
                            model: Some(p_model.clone()),
                            can_replace: false,
                            citations: citations.clone(),
                            rag_notice: r_notice.clone(),
                        },
                        transient: None,
                    });
                    post_wakeup(hwnd_raw, WM_APP_AI_EVENT);

                    if let Ok(run_id) = rt.start_run(req, move |ev| {
                        if escalated_cb.load(Ordering::Acquire) {
                            if let Ok(json) = serde_json::to_string(&ev) {
                                let _ = agent_tx.send(AgentUiMsg::ForwardEvent(json));
                                post_wakeup(hwnd_raw, WM_APP_AGENT_EVENT);
                            }
                            return;
                        }
                        match ev {
                            lumen::agent::types::AgentEvent::EscalatedToWindow {
                                ref session_id,
                                ..
                            } => {
                                escalated_cb.store(true, Ordering::Release);
                                if let Ok(json) = serde_json::to_string(&ev) {
                                    let _ = agent_tx.send(AgentUiMsg::Escalate {
                                        session_id: session_id.clone(),
                                        event_json: json,
                                    });
                                    post_wakeup(hwnd_raw, WM_APP_AGENT_EVENT);
                                }
                            }
                            lumen::agent::types::AgentEvent::TextDelta { delta, .. } => {
                                let mut out = output_buf.lock().unwrap_or_else(|e| e.into_inner());
                                out.push_str(&delta);
                                let cur_cites =
                                    cites_buf.lock().unwrap_or_else(|e| e.into_inner()).clone();
                                let _ = tx.send(AiStreamMsg {
                                    generation,
                                    state: TranslationStateView {
                                        mode: m_clone.clone(),
                                        status: "streaming".to_string(),
                                        source_text: src_text.clone(),
                                        target_lang: t_lang.clone(),
                                        output: out.clone(),
                                        error: None,
                                        provider_name: Some(p_name.clone()),
                                        model: Some(p_model.clone()),
                                        can_replace: false,
                                        citations: cur_cites,
                                        rag_notice: r_notice.clone(),
                                    },
                                    transient: None,
                                });
                                post_wakeup(hwnd_raw, WM_APP_AI_EVENT);
                            }
                            lumen::agent::types::AgentEvent::Citations { citations: c, .. } => {
                                let views: Vec<RagCitationView> = c
                                    .into_iter()
                                    .map(|x| RagCitationView {
                                        index: x.index,
                                        path: x.path,
                                        name: x.name,
                                        pdf_page: x.pdf_page,
                                        excerpt: x.excerpt,
                                    })
                                    .collect();
                                *cites_buf.lock().unwrap_or_else(|e| e.into_inner()) = views;
                            }
                            lumen::agent::types::AgentEvent::TurnDone {
                                answer,
                                transient,
                                cancelled,
                                ..
                            } => {
                                let cur_cites =
                                    cites_buf.lock().unwrap_or_else(|e| e.into_inner()).clone();
                                let _ = tx.send(AiStreamMsg {
                                    generation,
                                    state: TranslationStateView {
                                        mode: m_clone.clone(),
                                        status: if cancelled {
                                            "cancelled".to_string()
                                        } else {
                                            "done".to_string()
                                        },
                                        source_text: src_text.clone(),
                                        target_lang: t_lang.clone(),
                                        output: answer,
                                        error: None,
                                        provider_name: Some(p_name.clone()),
                                        model: Some(p_model.clone()),
                                        can_replace: false,
                                        citations: cur_cites,
                                        rag_notice: r_notice.clone(),
                                    },
                                    transient,
                                });
                                post_wakeup(hwnd_raw, WM_APP_AI_EVENT);
                            }
                            lumen::agent::types::AgentEvent::Error { message, .. } => {
                                let cur_cites =
                                    cites_buf.lock().unwrap_or_else(|e| e.into_inner()).clone();
                                let _ = tx.send(AiStreamMsg {
                                    generation,
                                    state: TranslationStateView {
                                        mode: m_clone.clone(),
                                        status: "error".to_string(),
                                        source_text: src_text.clone(),
                                        target_lang: t_lang.clone(),
                                        output: String::new(),
                                        error: Some(message),
                                        provider_name: Some(p_name.clone()),
                                        model: Some(p_model.clone()),
                                        can_replace: false,
                                        citations: cur_cites,
                                        rag_notice: r_notice.clone(),
                                    },
                                    transient: None,
                                });
                                post_wakeup(hwnd_raw, WM_APP_AI_EVENT);
                            }
                            _ => {}
                        }
                    }) {
                        let rt_cancel = Arc::clone(&rt);
                        let cancel_watch = Arc::clone(&cancel);
                        let _ = std::thread::Builder::new()
                            .name("lumen-win-ai-cancel".to_string())
                            .spawn(move || {
                                while !cancel_watch.load(Ordering::Acquire) {
                                    std::thread::sleep(Duration::from_millis(80));
                                    if escalated.load(Ordering::Acquire) {
                                        return;
                                    }
                                }
                                let _ = rt_cancel.cancel_run(&run_id);
                            });
                        return;
                    }
                }
            }

            let _ = std::thread::Builder::new()
                .name("lumen-win-ai".to_string())
                .spawn(move || {
                    let res = stream_prompt_grounded(
                        &mode,
                        &text,
                        &target_lang,
                        grounded_context.as_deref(),
                        &provider,
                        api_key.as_deref(),
                        &cancel,
                        |mut state| {
                            state.can_replace = can_replace && state.status == "done";
                            state.citations = citations.clone();
                            state.rag_notice = rag_notice.clone();
                            let _ = tx.send(AiStreamMsg {
                                generation,
                                state,
                                transient: None,
                            });
                            post_wakeup(hwnd_raw, WM_APP_AI_EVENT);
                        },
                    );
                    if let Err(err) = res {
                        let status = if cancel.load(Ordering::Relaxed) {
                            "cancelled"
                        } else {
                            "error"
                        };
                        let _ = tx.send(AiStreamMsg {
                            generation,
                            state: TranslationStateView {
                                mode,
                                status: status.to_string(),
                                source_text: text,
                                target_lang,
                                output: String::new(),
                                error: (!cancel.load(Ordering::Relaxed)).then(|| err.to_string()),
                                provider_name: Some(provider.name),
                                model: Some(provider.model),
                                can_replace: false,
                                citations,
                                rag_notice,
                            },
                            transient: None,
                        });
                        post_wakeup(hwnd_raw, WM_APP_AI_EVENT);
                    }
                });
        }

        fn spawn_currency_refresh(&self, notify_user: bool) {
            if self.currency_refreshing.replace(true) {
                return;
            }
            let hwnd_raw = self.hwnd.get();
            let tx = self.aux_tx.clone();
            let (cache_path, auto_refresh) = {
                let core = self.core.borrow();
                (
                    core.currency_cache_path(),
                    core.settings().currency_auto_refresh,
                )
            };
            let _ = std::thread::Builder::new()
                .name("lumen-win-fx".to_string())
                .spawn(move || {
                    let mut store = CurrencyRateStore::load(cache_path, auto_refresh);
                    let refresh_err = store.refresh_now().err().map(|e| e.to_string());
                    let result = match refresh_err {
                        None => Ok(store),
                        Some(err) => Err(err),
                    };
                    let _ = tx.send(AuxHostEvent::CurrencyUpdated {
                        result,
                        notify_user,
                    });
                    post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                });
        }

        fn spawn_bookmarks_refresh(&self) {
            if self.bookmarks_refreshing.replace(true) {
                return;
            }
            let hwnd_raw = self.hwnd.get();
            let tx = self.aux_tx.clone();
            let mut lib = self.core.borrow().bookmarks.clone();
            let _ = std::thread::Builder::new()
                .name("lumen-win-bookmarks".to_string())
                .spawn(move || {
                    lib.refresh_if_needed();
                    let _ = tx.send(AuxHostEvent::BookmarksUpdated(lib));
                    post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                });
        }

        fn spawn_fetch_ai_models(&self, base_url: String, api_key: Option<String>) {
            let hwnd_raw = self.hwnd.get();
            let tx = self.aux_tx.clone();
            let _ = std::thread::Builder::new()
                .name("lumen-win-ai-models".to_string())
                .spawn(move || {
                    let event = match list_models(&base_url, api_key.as_deref()) {
                        Ok(models) => AuxHostEvent::AiModels {
                            models,
                            error: None,
                        },
                        Err(err) => AuxHostEvent::AiModels {
                            models: Vec::new(),
                            error: Some(err.to_string()),
                        },
                    };
                    let _ = tx.send(event);
                    post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                });
        }

        fn spawn_test_ai_provider(
            &self,
            name: String,
            base_url: String,
            model: String,
            api_key: Option<String>,
        ) {
            let hwnd_raw = self.hwnd.get();
            let tx = self.aux_tx.clone();
            let _ = std::thread::Builder::new()
                .name("lumen-win-ai-test".to_string())
                .spawn(move || {
                    let result = test_provider(&base_url, &model, api_key.as_deref())
                        .map_err(|e| e.to_string());
                    let _ = tx.send(AuxHostEvent::AiProviderTest { name, result });
                    post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                });
        }

        fn spawn_run_script(
            &self,
            entry: ScriptEntry,
            argument: Option<String>,
            selected_paths: Vec<String>,
        ) {
            let hwnd_raw = self.hwnd.get();
            let tx = self.script_tx.clone();
            let mode = entry.mode;
            let _ = std::thread::Builder::new()
                .name("lumen-win-script".to_string())
                .spawn(move || {
                    let out = execute_script_with_selected_paths(
                        &entry,
                        argument.as_deref(),
                        &selected_paths,
                        Duration::from_secs(30),
                    );
                    let _ = tx.send((mode, out));
                    post_wakeup(hwnd_raw, WM_APP_SCRIPT_EVENT);
                });
        }

        fn spawn_content_scope_preview(&self, scope: IndexScopeView) {
            let hwnd_raw = self.hwnd.get();
            let tx = self.aux_tx.clone();
            let engine = self.core.borrow().engine().clone();
            let _ = std::thread::Builder::new()
                .name("lumen-win-scope-preview".to_string())
                .spawn(move || {
                    let result = engine
                        .preview_content_scope(&scope)
                        .map_err(|e| e.to_string());
                    let _ = tx.send(AuxHostEvent::ContentScopePreviewReady(result));
                    post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                });
        }

        fn spawn_diagnose_file(&self, path: PathBuf) {
            let hwnd_raw = self.hwnd.get();
            let tx = self.aux_tx.clone();
            let engine = self.core.borrow().engine().clone();
            let _ = std::thread::Builder::new()
                .name("lumen-win-diagnose".to_string())
                .spawn(move || {
                    let diag = engine.diagnose_file(&path);
                    let _ = tx.send(AuxHostEvent::FileDiagnosisReady(diag));
                    post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                });
        }

        fn spawn_refresh_external_volumes(&self) {
            if self.volumes_refreshing.replace(true) {
                return;
            }
            let hwnd_raw = self.hwnd.get();
            let tx = self.aux_tx.clone();
            let engine = self.core.borrow().engine().clone();
            if std::thread::Builder::new()
                .name("lumen-win-volumes".to_string())
                .spawn(move || {
                    let volumes = engine.list_external_volumes();
                    let _ = tx.send(AuxHostEvent::ExternalVolumesRefreshed(volumes));
                    post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                })
                .is_err()
            {
                self.volumes_refreshing.set(false);
            }
        }

        fn spawn_refresh_settings_probes(&self) {
            if self.settings_probes_refreshing.replace(true) {
                return;
            }
            let hwnd_raw = self.hwnd.get();
            let tx = self.aux_tx.clone();
            let (engine, gemma_home_dir) = {
                let core = self.core.borrow();
                (core.engine().clone(), core.gemma_home_dir())
            };
            if std::thread::Builder::new()
                .name("lumen-win-probes".to_string())
                .spawn(move || {
                    let mft_volumes = detect_ntfs_volumes();
                    let ocr_languages = lumen::available_ocr_languages();
                    let gemma_home = inspect_gemma_home(&gemma_home_dir);
                    let gemma_counts = engine.gemma_coverage_counts();
                    let external_volumes = engine.list_external_volumes();
                    let _ = engine.refresh_cached_scope_view();
                    let _ = engine.refresh_cached_status();
                    let _ = tx.send(AuxHostEvent::SettingsProbesReady {
                        mft_volumes,
                        ocr_languages,
                        gemma_home,
                        gemma_counts,
                        external_volumes,
                    });
                    post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                })
                .is_err()
            {
                self.settings_probes_refreshing.set(false);
            }
        }

        fn spawn_gemma_download(
            &self,
            include_projector: bool,
            mirror: &str,
            cancel: Arc<AtomicBool>,
        ) {
            let hwnd_raw = self.hwnd.get();
            let tx = self.aux_tx.clone();
            let is_zh = self.core.borrow().is_zh();
            let (primary_mirror, fallback_mirror) =
                if WinSettings::normalize_gemma_mirror(mirror) == "hf_mirror" {
                    (GemmaMirror::HfMirror, GemmaMirror::HuggingFace)
                } else {
                    (GemmaMirror::HuggingFace, GemmaMirror::HfMirror)
                };
            let _ = std::thread::Builder::new()
                .name("lumen-win-gemma-dl".to_string())
                .spawn(move || {
                    let home = crate::paths::gemma_home();
                    let status = inspect_gemma_home(&home);
                    let mut assets = vec![(
                        if is_zh { "文本模型" } else { "text model" },
                        home.join(GEMMA_MODEL_FILENAME),
                        GEMMA_MODEL_SIZE,
                        GEMMA_MODEL_SHA256,
                        model_download_url(primary_mirror),
                        model_download_url(fallback_mirror),
                    )];
                    if include_projector {
                        assets.push((
                            if is_zh {
                                "图像投影模型"
                            } else {
                                "image projector"
                            },
                            home.join(GEMMA_PROJECTOR_FILENAME),
                            GEMMA_PROJECTOR_SIZE,
                            GEMMA_PROJECTOR_SHA256,
                            projector_download_url(primary_mirror),
                            projector_download_url(fallback_mirror),
                        ));
                    }
                    let runtime_spec = if !status.has_runtime {
                        Some(runtime_archive_spec(cached_hardware_capability()))
                    } else {
                        None
                    };
                    let total_all: u64 = assets
                        .iter()
                        .map(|a| a.2)
                        .sum::<u64>()
                        .saturating_add(runtime_spec.map_or(0, |(_, sz, _)| sz));
                    let mut completed: u64 = 0;
                    let mut last_pct: Option<u8> = None;
                    let mut last_emit = Instant::now() - Duration::from_secs(1);

                    let run = || -> Result<()> {
                        ensure_private_dir(&home)?;
                        for (label, dest, size, sha256, primary_url, mirror_url) in assets {
                            if cancel.load(Ordering::Relaxed) {
                                anyhow::bail!("download cancelled");
                            }
                            if verify_file_size_and_sha256(&dest, size, sha256).is_ok() {
                                completed = completed.saturating_add(size);
                                let pct = ((completed.saturating_mul(100)) / total_all.max(1)).min(100) as u8;
                                last_pct = Some(pct);
                                let msg = if is_zh {
                                    format!("已校验{label} ({pct}%)")
                                } else {
                                    format!("Verified {label} ({pct}%)")
                                };
                                let _ = tx.send(AuxHostEvent::GemmaDownloadProgress {
                                    pct: Some(pct),
                                    message: msg,
                                });
                                post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                                continue;
                            }

                            let mut emit_progress = |dl: u64, _total: u64| {
                                let overall = completed.saturating_add(dl);
                                let pct =
                                    ((overall.saturating_mul(100)) / total_all.max(1)).min(100) as u8;
                                if last_pct != Some(pct)
                                    && last_emit.elapsed() >= Duration::from_millis(200)
                                {
                                    last_pct = Some(pct);
                                    last_emit = Instant::now();
                                    let mb_done = overall / (1024 * 1024);
                                    let mb_total = total_all / (1024 * 1024);
                                    let msg = if is_zh {
                                        format!(
                                            "正在下载{label}：{mb_done}/{mb_total} MB ({pct}%)"
                                        )
                                    } else {
                                        format!(
                                            "Downloading {label}: {mb_done}/{mb_total} MB ({pct}%)"
                                        )
                                    };
                                    let _ = tx.send(AuxHostEvent::GemmaDownloadProgress {
                                        pct: Some(pct),
                                        message: msg,
                                    });
                                    post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                                }
                            };

                            let primary_res = download_verified_file(
                                primary_url,
                                &dest,
                                size,
                                sha256,
                                &cancel,
                                false,
                                &mut emit_progress,
                            );
                            if let Err(primary_err) = primary_res {
                                if cancel.load(Ordering::Relaxed) {
                                    return Err(primary_err);
                                }
                                download_verified_file(
                                    mirror_url,
                                    &dest,
                                    size,
                                    sha256,
                                    &cancel,
                                    false,
                                    &mut emit_progress,
                                )
                                .with_context(|| {
                                    format!(
                                        "primary mirror failed ({primary_err}); fallback mirror failed"
                                    )
                                })?;
                            }
                            completed = completed.saturating_add(size);
                        }

                        if let Some((runtime_url, runtime_size, runtime_sha256)) = runtime_spec {
                            if cancel.load(Ordering::Relaxed) {
                                anyhow::bail!("download cancelled");
                            }
                            let archive_dest = home.join("runtime-archive.zip");
                            let mut emit_runtime_progress = |dl: u64, _total: u64| {
                                let overall = completed.saturating_add(dl);
                                let pct =
                                    ((overall.saturating_mul(100)) / total_all.max(1)).min(100) as u8;
                                if last_pct != Some(pct)
                                    && last_emit.elapsed() >= Duration::from_millis(200)
                                {
                                    last_pct = Some(pct);
                                    last_emit = Instant::now();
                                    let mb_done = overall / (1024 * 1024);
                                    let mb_total = total_all / (1024 * 1024);
                                    let msg = if is_zh {
                                        format!(
                                            "正在下载 llama.cpp 运行时：{mb_done}/{mb_total} MB ({pct}%)"
                                        )
                                    } else {
                                        format!(
                                            "Downloading llama.cpp runtime: {mb_done}/{mb_total} MB ({pct}%)"
                                        )
                                    };
                                    let _ = tx.send(AuxHostEvent::GemmaDownloadProgress {
                                        pct: Some(pct),
                                        message: msg,
                                    });
                                    post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                                }
                            };
                            let dl_res = download_verified_file(
                                runtime_url,
                                &archive_dest,
                                runtime_size,
                                runtime_sha256,
                                &cancel,
                                false,
                                &mut emit_runtime_progress,
                            );
                            if let Err(err) = dl_res {
                                let _ = fs::remove_file(&archive_dest);
                                return Err(err);
                            }
                            let _ = tx.send(AuxHostEvent::GemmaDownloadProgress {
                                pct: Some(99),
                                message: if is_zh {
                                    "正在安装 llama.cpp 运行时…".to_string()
                                } else {
                                    "Installing llama.cpp runtime...".to_string()
                                },
                            });
                            post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                            let install_res = install_verified_runtime_archive(
                                &archive_dest,
                                &home.join("runtime"),
                            );
                            let _ = fs::remove_file(&archive_dest);
                            install_res?;
                        }
                        Ok(())
                    };

                    let res = run();
                    let cancelled = cancel.load(Ordering::Relaxed);
                    let _ = tx.send(AuxHostEvent::GemmaDownloadFinished {
                        result: res.map_err(|e| e.to_string()),
                        cancelled,
                    });
                    post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                });
        }

        fn spawn_empty_recycle_bin(&self) {
            let hwnd_raw = self.hwnd.get();
            let tx = self.aux_tx.clone();
            let _ = std::thread::Builder::new()
                .name("lumen-win-empty-trash".to_string())
                .spawn(move || {
                    let result = crate::actions::empty_recycle_bin().map_err(|e| e.to_string());
                    let _ = tx.send(AuxHostEvent::EmptyRecycleBinFinished(result));
                    post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                });
        }

        fn spawn_gemma_index(&self) {
            let hwnd_raw = self.hwnd.get();
            let tx = self.aux_tx.clone();
            let (engine, backend, local_url, local_model) = {
                let core = self.core.borrow();
                let s = core.settings();
                (
                    core.engine().clone(),
                    s.embedding_backend.clone(),
                    s.local_openai_url.clone(),
                    s.local_openai_model.clone(),
                )
            };
            let _ = std::thread::Builder::new()
                .name("lumen-win-gemma-idx".to_string())
                .spawn(move || {
                    let result = engine
                        .run_embedding_index_now(&backend, &local_url, &local_model)
                        .map_err(|e| e.to_string());
                    let _ = tx.send(AuxHostEvent::GemmaIndexFinished { result });
                    post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                });
        }

        fn spawn_test_local_openai_embedding(&self, url: String, model: String) {
            let hwnd_raw = self.hwnd.get();
            let tx = self.aux_tx.clone();
            let _ = std::thread::Builder::new()
                .name("lumen-win-embed-test".to_string())
                .spawn(move || {
                    let result = EngineHandle::test_local_openai_embedding(&url, &model);
                    let _ = tx.send(AuxHostEvent::LocalOpenAiEmbeddingTested { result });
                    post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                });
        }

        fn spawn_import_offline_gemma(&self, src_path: PathBuf, gemma_home: PathBuf) {
            let hwnd_raw = self.hwnd.get();
            let tx = self.aux_tx.clone();
            let _ = std::thread::Builder::new()
                .name("lumen-win-gemma-import".to_string())
                .spawn(move || {
                    let result = import_offline_gemma_asset(&src_path, &gemma_home)
                        .map_err(|e| e.to_string());
                    let _ = tx.send(AuxHostEvent::OfflineGemmaImported { result });
                    post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                });
        }

        fn spawn_warm_gemma_session(&self) {
            if self.gemma_warming.replace(true) {
                return;
            }
            let hwnd_raw = self.hwnd.get();
            let tx = self.aux_tx.clone();
            let engine = self.core.borrow().engine().clone();
            let _ = std::thread::Builder::new()
                .name("lumen-win-gemma-warm".to_string())
                .spawn(move || {
                    let _ = engine.warm_gemma_session();
                    let _ = tx.send(AuxHostEvent::GemmaSessionWarmed);
                    post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                });
        }

        fn spawn_deferred_shell_action(&self, action_id: String, path: String) {
            let hwnd_raw = self.hwnd.get();
            let tx = self.aux_tx.clone();
            let _ = std::thread::Builder::new()
                .name("lumen-win-action".to_string())
                .spawn(move || {
                    if let Err(err) = perform_deferred_shell_action(&action_id, &path) {
                        let _ = tx.send(AuxHostEvent::ActionError(err.to_string()));
                        post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                    }
                });
        }

        fn spawn_check_for_updates(&self) {
            let hwnd_raw = self.hwnd.get();
            let tx = self.aux_tx.clone();
            let channel = self.core.borrow().settings().update_channel;
            let _ = std::thread::Builder::new()
                .name("lumen-win-update-check".to_string())
                .spawn(move || {
                    let outcome = check_for_updates_for_channel(
                        None,
                        env!("CARGO_PKG_VERSION"),
                        channel,
                        false,
                    );
                    let _ = tx.send(AuxHostEvent::UpdateCheckCompleted(outcome));
                    post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                });
        }

        fn spawn_download_verified_update(
            &self,
            manifest: WindowsReleaseManifest,
            dest_dir: PathBuf,
            cancel: Arc<AtomicBool>,
        ) {
            let hwnd_raw = self.hwnd.get();
            let tx = self.aux_tx.clone();
            let _ = std::thread::Builder::new()
                .name("lumen-win-update-dl".to_string())
                .spawn(move || {
                    let res = ensure_private_dir(&dest_dir)
                        .and_then(|()| {
                            download_verified_installer(&manifest, &dest_dir, &cancel, false)
                        })
                        .map_err(|e| e.to_string());
                    let _ = tx.send(AuxHostEvent::UpdateDownloadCompleted(res));
                    post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                });
        }

        fn execute_window_command(&self, cmd_id: &str, target_hwnd: isize) {
            let is_zh = self.core.borrow().is_zh();
            self.hide_panel();
            let Some(cmd) = parse_window_command_id(cmd_id) else {
                let msg = if is_zh {
                    format!("不支持的窗口指令：{cmd_id}")
                } else {
                    format!("Unsupported window command: {cmd_id}")
                };
                self.send_toast(msg, true);
                return;
            };
            let target_opt = (target_hwnd != 0).then_some(target_hwnd);
            let launcher_opt = self.main_hwnd().map(|h| h.0 as isize);
            match self.window_controller.borrow_mut().execute_localized(
                &cmd,
                target_opt,
                launcher_opt,
                is_zh,
            ) {
                Ok(report) => {
                    if let Some(msg) = report.message {
                        self.send_toast(msg, false);
                    }
                }
                Err(err) => {
                    self.send_toast(err.to_string(), true);
                }
            }
        }

        fn execute_quick_switch_effect(&self, dialog: &DialogContext, path: &Path, is_dir: bool) {
            self.hide_floating_preview(false);
            if !crate::quick_switch::Win32DialogAdapter::restore_dialog_focus_and_wait(
                dialog,
                || {
                    self.hide_panel();
                },
            ) {
                let msg = if self.core.borrow().is_zh() {
                    "目标文件对话框已失去焦点或已关闭，无法完成快速切换"
                } else {
                    "Target file dialog lost focus; Quick Switch aborted"
                };
                self.send_toast(msg, true);
                return;
            }
            let adapter = crate::quick_switch::Win32DialogAdapter::new();
            match crate::quick_switch::execute_quick_switch(&adapter, dialog, path, is_dir) {
                Ok(
                    SwitchOutcome::Switched
                    | SwitchOutcome::SwitchedFolder
                    | SwitchOutcome::SelectedFile
                    | SwitchOutcome::SwitchedDirectoryPreservingName,
                ) => {}
                Ok(SwitchOutcome::AbortedFocusLost | SwitchOutcome::NoActiveDialog) => {
                    let msg = if self.core.borrow().is_zh() {
                        "目标文件对话框已失去焦点或已关闭，无法完成快速切换"
                    } else {
                        "Target file dialog lost focus or closed"
                    };
                    self.send_toast(msg, true);
                }
                Ok(SwitchOutcome::Unsupported(reason)) => self.send_toast(reason, true),
                Err(err) => self.send_toast(err.to_string(), true),
            }
        }

        fn paste_text_into_target(&self, text: &str, target_hwnd: isize) {
            let is_zh = self.core.borrow().is_zh();
            match write_clipboard_text_with_seq(text) {
                Ok(seq) => {
                    self.core.borrow_mut().mark_clipboard_self_write(seq, true);
                    self.hide_panel();
                    if target_hwnd != 0 {
                        let target = HWND(target_hwnd as *mut core::ffi::c_void);
                        if unsafe { IsWindow(Some(target)).as_bool() }
                            && wait_for_foreground_hwnd(target)
                        {
                            send_ctrl_v();
                            return;
                        }
                    }
                    let msg = if is_zh {
                        "已复制到剪贴板（目标窗口未就绪，请按 Ctrl+V 粘贴）"
                    } else {
                        "Copied to clipboard (press Ctrl+V to paste)"
                    };
                    self.send_toast(msg, false);
                }
                Err(err) => {
                    let msg = if is_zh {
                        format!("写入剪贴板失败：{err}")
                    } else {
                        format!("Failed to write clipboard: {err}")
                    };
                    self.send_toast(msg, true);
                }
            }
        }

        fn paste_clipboard_item_into_target(
            &self,
            item: &ClipboardHistoryItem,
            target_hwnd: isize,
        ) {
            let is_zh = self.core.borrow().is_zh();
            match restore_clipboard_item_with_seq(item) {
                Ok(seq) => {
                    self.core.borrow_mut().mark_clipboard_self_write(seq, true);
                    self.hide_panel();
                    if target_hwnd != 0 {
                        let target = HWND(target_hwnd as *mut core::ffi::c_void);
                        if unsafe { IsWindow(Some(target)).as_bool() }
                            && wait_for_foreground_hwnd(target)
                        {
                            send_ctrl_v();
                            return;
                        }
                    }
                    let msg = if is_zh {
                        "已复制到剪贴板（目标窗口未就绪，请按 Ctrl+V 粘贴）"
                    } else {
                        "Copied to clipboard (press Ctrl+V to paste)"
                    };
                    self.send_toast(msg, false);
                }
                Err(err) => {
                    let msg = if is_zh {
                        format!("写入剪贴板失败：{err}")
                    } else {
                        format!("Failed to write clipboard: {err}")
                    };
                    self.send_toast(msg, true);
                }
            }
        }

        fn copy_text_with_toast(&self, text: &str, toast_message: Option<String>) {
            let is_zh = self.core.borrow().is_zh();
            match write_clipboard_text_with_seq(text) {
                Ok(seq) => {
                    self.core.borrow_mut().mark_clipboard_self_write(seq, true);
                    if let Some(msg) = toast_message {
                        self.send_toast(msg, false);
                    }
                }
                Err(err) => {
                    let msg = if is_zh {
                        format!("复制文本失败：{err}")
                    } else {
                        format!("Failed to copy text: {err}")
                    };
                    self.send_toast(msg, true);
                }
            }
        }

        fn copy_clipboard_item_with_toast(
            &self,
            item: &ClipboardHistoryItem,
            toast_message: Option<String>,
        ) {
            let is_zh = self.core.borrow().is_zh();
            match restore_clipboard_item_with_seq(item) {
                Ok(seq) => {
                    self.core.borrow_mut().mark_clipboard_self_write(seq, true);
                    if let Some(msg) = toast_message {
                        self.send_toast(msg, false);
                    }
                }
                Err(err) => {
                    let msg = if is_zh {
                        format!("复制剪贴板条目失败：{err}")
                    } else {
                        format!("Failed to copy clipboard item: {err}")
                    };
                    self.send_toast(msg, true);
                }
            }
        }

        fn replace_foreground_selection(&self, target_hwnd: isize, text: &str) {
            self.hide_panel();
            let tracker_handle = self.core.borrow().clipboard_tracker_handle();
            let adapter = Win32SelectionAdapter::with_clipboard_tracker(tracker_handle);
            match adapter.replace_foreground_selection(target_hwnd, text) {
                Ok(true) => {
                    self.core.borrow_mut().mark_clipboard_consumed_or_stripped();
                }
                Ok(false) | Err(_) => {
                    let msg = if self.core.borrow().is_zh() {
                        "已复制到剪贴板（当前控件为只读或不支持原地替换）"
                    } else {
                        "Copied result (foreground control is read-only)"
                    };
                    self.copy_text_with_toast(text, Some(msg.to_string()));
                }
            }
        }

        fn drain_inbound_messages(self: &Rc<Self>) {
            while let Ok(msg) = self.inbound_rx.try_recv() {
                self.core
                    .borrow_mut()
                    .set_settings_window_visible(self.settings_window.is_visible());
                let effects = self.core.borrow_mut().handle_ui_message(msg);
                self.execute_effects(effects);
            }
        }

        fn drain_preview_events(self: &Rc<Self>) {
            while let Ok(msg) = self.preview_rx.try_recv() {
                let effects = match msg {
                    PreviewWorkerMsg::Hydration(hyd) => {
                        self.core.borrow_mut().handle_preview_hydration_event(hyd)
                    }
                    PreviewWorkerMsg::Render(render) => self
                        .core
                        .borrow_mut()
                        .handle_preview_render_completed(render),
                };
                self.execute_effects(effects);
            }
        }

        fn drain_search_events(self: &Rc<Self>) {
            while let Ok(ev) = self.search_rx.try_recv() {
                let effects = self.core.borrow_mut().handle_search_worker_event(ev);
                self.execute_effects(effects);
            }
        }

        fn drain_ai_events(&self) {
            while let Ok(msg) = self.ai_rx.try_recv() {
                if msg.generation == self.core.borrow().ai_request_gen() {
                    if msg.transient.is_some() {
                        self.core.borrow_mut().set_last_transient_qa(msg.transient);
                    }
                    self.send_to_ui(HostToUi::AiStreamUpdate(msg.state));
                }
            }
        }

        fn drain_agent_events(&self) {
            while let Ok(msg) = self.agent_rx.try_recv() {
                match msg {
                    AgentUiMsg::ForwardEvent(event_json) => {
                        self.agent_window
                            .send_to_ui(&HostToUi::AgentEvent { event_json });
                    }
                    AgentUiMsg::Escalate {
                        session_id,
                        event_json,
                    } => {
                        self.open_agent_window(Some(&session_id), None);
                        self.agent_window
                            .send_to_ui(&HostToUi::AgentEvent { event_json });
                    }
                }
            }
        }

        fn drain_script_events(self: &Rc<Self>) {
            while let Ok((mode, output)) = self.script_rx.try_recv() {
                let effects = self.core.borrow_mut().handle_script_output(mode, output);
                self.execute_effects(effects);
            }
        }

        fn drain_aux_events(self: &Rc<Self>) {
            while let Ok(event) = self.aux_rx.try_recv() {
                let is_zh = self.core.borrow().is_zh();
                match event {
                    AuxHostEvent::AppsDiscovered(apps) => {
                        self.core.borrow_mut().refresh_apps(apps);
                        let msg = self.core.borrow().state_update_message();
                        self.send_to_ui(msg);
                        self.resize_main_only();
                    }
                    AuxHostEvent::ScriptsLoaded(scripts) => {
                        self.core.borrow_mut().update_scripts_catalog(scripts);
                        let msg = self.core.borrow().state_update_message();
                        self.send_to_ui(msg);
                        self.resize_main_only();
                    }
                    AuxHostEvent::CurrencyUpdated {
                        result,
                        notify_user,
                    } => {
                        self.currency_refreshing.set(false);
                        match result {
                            Ok(store) => {
                                self.core.borrow_mut().update_currency_snapshot(store);
                                let msg = self.core.borrow().state_update_message();
                                self.send_to_ui(msg);
                                self.push_settings_snapshot();
                                if notify_user {
                                    let msg = if is_zh {
                                        "已更新汇率"
                                    } else {
                                        "Updated exchange rates"
                                    };
                                    self.send_toast(msg, false);
                                }
                            }
                            Err(err) => {
                                if notify_user {
                                    let msg = if is_zh {
                                        format!("刷新汇率失败：{err}")
                                    } else {
                                        format!("Exchange rate refresh failed: {err}")
                                    };
                                    self.send_toast(msg, true);
                                }
                            }
                        }
                    }
                    AuxHostEvent::BookmarksUpdated(lib) => {
                        self.bookmarks_refreshing.set(false);
                        self.last_bookmarks_refresh.set(Some(Instant::now()));
                        self.core.borrow_mut().update_bookmarks_library(lib);
                        let msg = self.core.borrow().state_update_message();
                        self.send_to_ui(msg);
                    }
                    AuxHostEvent::AiModels { models, error } => {
                        self.settings_window
                            .send_to_ui(&HostToUi::AiModelsResult { models, error });
                    }
                    AuxHostEvent::AiProviderTest { name, result } => match result {
                        Ok(()) => {
                            let msg = if is_zh {
                                format!("AI 服务商“{name}”连接正常")
                            } else {
                                format!("AI provider '{name}' is ready")
                            };
                            self.send_toast(msg, false);
                        }
                        Err(err) => {
                            let msg = if is_zh {
                                format!("AI 连接测试失败（{name}）：{err}")
                            } else {
                                format!("AI test failed ({name}): {err}")
                            };
                            self.send_toast(msg, true);
                        }
                    },
                    AuxHostEvent::GemmaDownloadProgress { pct, message } => {
                        let effects = self
                            .core
                            .borrow_mut()
                            .handle_gemma_download_progress(pct, message);
                        self.execute_effects(effects);
                    }
                    AuxHostEvent::GemmaDownloadFinished { result, cancelled } => {
                        let effects = self
                            .core
                            .borrow_mut()
                            .handle_gemma_download_finished(result, cancelled);
                        self.execute_effects(effects);
                    }
                    AuxHostEvent::GemmaIndexFinished { result } => {
                        let effects = self.core.borrow_mut().handle_gemma_index_finished(result);
                        self.execute_effects(effects);
                    }
                    AuxHostEvent::GemmaSessionWarmed => {
                        self.gemma_warming.set(false);
                        self.core.borrow_mut().refresh_results();
                        let msg = self.core.borrow().state_update_message();
                        self.send_to_ui(msg);
                        self.resize_main_only();
                    }
                    AuxHostEvent::LocalOpenAiEmbeddingTested { result } => {
                        let effects = self
                            .core
                            .borrow_mut()
                            .handle_local_openai_embedding_tested(result);
                        self.execute_effects(effects);
                    }
                    AuxHostEvent::OfflineGemmaImported { result } => {
                        let effects = self.core.borrow_mut().handle_offline_gemma_imported(result);
                        self.execute_effects(effects);
                    }
                    AuxHostEvent::UpdateCheckCompleted(outcome) => {
                        self.core
                            .borrow_mut()
                            .set_settings_window_visible(self.settings_window.is_visible());
                        let effects = self
                            .core
                            .borrow_mut()
                            .handle_update_check_completed_with_mode(outcome, false);
                        self.execute_effects(effects);
                    }
                    AuxHostEvent::AutoUpdateCheckCompleted(outcome) => {
                        self.core
                            .borrow_mut()
                            .set_settings_window_visible(self.settings_window.is_visible());
                        let effects = self
                            .core
                            .borrow_mut()
                            .handle_update_check_completed_with_mode(outcome, true);
                        self.execute_effects(effects);
                    }
                    AuxHostEvent::UpdateDownloadCompleted(result) => {
                        self.core
                            .borrow_mut()
                            .set_settings_window_visible(self.settings_window.is_visible());
                        let effects = self
                            .core
                            .borrow_mut()
                            .handle_update_download_completed(result);
                        self.execute_effects(effects);
                    }
                    AuxHostEvent::EmptyRecycleBinFinished(res) => {
                        let is_zh = self.core.borrow().is_zh();
                        match res {
                            Ok(RecycleBinOutcome::Emptied) => {
                                let msg = if is_zh {
                                    "已清空回收站"
                                } else {
                                    "Emptied Recycle Bin"
                                };
                                self.send_toast(msg, false);
                            }
                            Ok(RecycleBinOutcome::AlreadyEmpty) => {
                                let msg = if is_zh {
                                    "回收站已为空"
                                } else {
                                    "Recycle Bin is already empty"
                                };
                                self.send_toast(msg, false);
                            }
                            Ok(RecycleBinOutcome::Cancelled) => {}
                            Err(err) => {
                                let msg = if is_zh {
                                    format!("清空回收站失败：{err}")
                                } else {
                                    format!("Failed to empty Recycle Bin: {err}")
                                };
                                self.send_toast(msg, true);
                            }
                        }
                    }
                    AuxHostEvent::ContentScopePreviewReady(result) => {
                        self.core
                            .borrow_mut()
                            .set_settings_window_visible(self.settings_window.is_visible());
                        let effects = self
                            .core
                            .borrow_mut()
                            .handle_content_scope_preview_ready(result);
                        self.execute_effects(effects);
                    }
                    AuxHostEvent::FileDiagnosisReady(diag) => {
                        self.core.borrow_mut().set_file_diagnosis(diag);
                        self.push_settings_snapshot();
                    }
                    AuxHostEvent::ExternalVolumesRefreshed(volumes) => {
                        self.volumes_refreshing.set(false);
                        self.core.borrow_mut().set_external_volumes(volumes);
                        self.push_settings_snapshot();
                    }
                    AuxHostEvent::SettingsProbesReady {
                        mft_volumes,
                        ocr_languages,
                        gemma_home,
                        gemma_counts,
                        external_volumes,
                    } => {
                        self.settings_probes_refreshing.set(false);
                        {
                            let mut core = self.core.borrow_mut();
                            core.cached_mft_volumes = mft_volumes;
                            core.cached_ocr_languages = ocr_languages;
                            core.cached_gemma_home = Some(gemma_home);
                            core.cached_gemma_counts = gemma_counts;
                            core.set_external_volumes(external_volumes);
                        }
                        self.push_settings_snapshot();
                    }
                    AuxHostEvent::ActionError(err) => {
                        self.send_toast(err, true);
                    }
                }
            }
        }

        fn execute_effects(self: &Rc<Self>, effects: Vec<HostEffect>) {
            let hiding_panel = effects
                .iter()
                .any(|e| matches!(e, HostEffect::HidePanel | HostEffect::OpenSettingsWindow(_)));
            for effect in effects {
                match effect {
                    HostEffect::SendToUi(msg) => self.send_to_ui(msg),
                    HostEffect::SendToSettings(msg) => {
                        if self.settings_window.is_visible()
                            || !matches!(msg, HostToUi::SettingsSnapshot(_))
                        {
                            self.settings_window.send_to_ui(&msg);
                        }
                    }
                    HostEffect::PushSelectionUpdate(selected_index) => {
                        self.send_to_ui(HostToUi::SelectionUpdate { selected_index });
                    }
                    HostEffect::ResizePanel => self.resize_main_only(),
                    HostEffect::HidePanel => self.hide_panel(),
                    HostEffect::ShowFloatingPreview(state) => {
                        self.show_floating_preview(state);
                    }
                    HostEffect::HideFloatingPreview => self.hide_floating_preview(!hiding_panel),
                    HostEffect::RebindHotKey(cfg) => self.register_hotkey(cfg),
                    HostEffect::SyncQuickLookHook(enabled) => self.sync_quicklook_hook(enabled),
                    HostEffect::PerformShellAction { action_id, path } => {
                        self.spawn_deferred_shell_action(action_id, path);
                    }
                    HostEffect::EmptyRecycleBin => self.spawn_empty_recycle_bin(),
                    HostEffect::OpenSettingsWindow(tab) => {
                        self.open_settings_window(tab.as_deref());
                    }
                    HostEffect::OpenAgentWindow {
                        select_session_id,
                        initial_prompt,
                    } => {
                        self.open_agent_window(select_session_id.as_deref(), initial_prompt);
                    }
                    HostEffect::SendToAgent(msg) => {
                        self.agent_window.send_to_ui(&msg);
                    }
                    HostEffect::StartAgentWorkspaceRun {
                        session_id,
                        prompt,
                        workspace_dir,
                        active_skill,
                    } => {
                        self.start_agent_workspace_run(
                            session_id,
                            prompt,
                            workspace_dir,
                            active_skill,
                        );
                    }
                    HostEffect::PickAgentWorkspaceFolder => {
                        let is_zh = self.core.borrow().is_zh();
                        let title = if is_zh {
                            "选择工作区目录"
                        } else {
                            "Select Workspace Folder"
                        };
                        if let Ok(Some(picked)) =
                            SettingsWindow::pick_folder_dialog(self.agent_window.hwnd(), title)
                        {
                            self.agent_window.send_to_ui(&HostToUi::PickedFolder {
                                target: "agent_workspace".to_string(),
                                path: picked.to_string_lossy().into_owned(),
                            });
                        }
                    }
                    HostEffect::LaunchAgentTerminal { command, cwd } => {
                        let _ =
                            crate::agent_window::launch_terminal_handoff(&command, cwd.as_deref());
                    }
                    HostEffect::RefreshSettingsProbes => {
                        self.spawn_refresh_settings_probes();
                    }
                    HostEffect::UpdateTheme(dark) => {
                        let main_backdrop = if let Some(mh) = self.main_hwnd() {
                            let active = apply_window_theme_and_corners(mh, dark);
                            self.main_backdrop_active.set(active);
                            if let Some(wv) = self.main_webview.borrow().as_ref() {
                                wv.set_transparent_background(active);
                            }
                            unsafe {
                                let _ = InvalidateRect(Some(mh), None, true);
                            }
                            active
                        } else {
                            false
                        };
                        if let Some(fh) = self.floating_hwnd() {
                            apply_window_corners_and_dark_mode(fh, dark);
                        }
                        self.settings_window.set_dark_mode(dark);
                        self.agent_window.set_dark_mode(dark);
                        let settings_backdrop = self.settings_window.is_backdrop_active();
                        let state_msg = {
                            let mut core = self.core.borrow_mut();
                            core.set_backdrop_active(main_backdrop);
                            core.set_settings_backdrop_active(settings_backdrop);
                            core.state_update_message()
                        };
                        self.send_to_ui(state_msg);
                        self.push_settings_snapshot();
                    }
                    HostEffect::UpdateLocale(is_zh) => {
                        let locale = self.core.borrow().locale().to_string();
                        self.settings_window
                            .set_title(settings_window_title_for_locale(&locale));
                        self.agent_window
                            .set_title(crate::i18n::t(&locale, "agent.window_title"));
                        if let Some(fh) = self.floating_hwnd() {
                            let title = if is_zh {
                                FLOATING_WINDOW_TITLE_ZH
                            } else {
                                FLOATING_WINDOW_TITLE
                            };
                            unsafe {
                                let _ = SetWindowTextW(fh, title);
                            }
                        }
                        let idx_status = self.core.borrow().engine().cached_status();
                        let tip = format_tray_tooltip(&idx_status, is_zh);
                        self.tray.borrow().update_tooltip(&tip);
                    }
                    HostEffect::ScheduleAsyncSearch {
                        generation,
                        state,
                        lane1_rows,
                        settings,
                        captured_context,
                        locale,
                        frecency,
                        now_ms,
                    } => {
                        self.schedule_async_search(AsyncSearchJob {
                            generation,
                            state,
                            lane1_rows,
                            settings,
                            captured_context,
                            locale,
                            frecency,
                            now_ms,
                        });
                    }
                    HostEffect::StartPreviewRender {
                        generation,
                        path,
                        query,
                        sheet_index,
                        page,
                        locale,
                        floating,
                        allow_cloud_download,
                        debounce_ms,
                    } => {
                        self.schedule_preview_render(PreviewRenderJob {
                            generation,
                            path,
                            query,
                            sheet_index,
                            page,
                            locale,
                            floating,
                            allow_cloud_download,
                            debounce_ms,
                        });
                    }
                    HostEffect::StartPreviewHydration {
                        generation,
                        path,
                        name,
                        provider,
                        floating,
                        cancel,
                    } => {
                        self.spawn_preview_hydration(
                            generation, path, name, provider, floating, cancel,
                        );
                    }
                    HostEffect::ExecuteWindowCommand {
                        cmd_id,
                        target_hwnd,
                    } => {
                        self.execute_window_command(&cmd_id, target_hwnd);
                    }
                    HostEffect::StartAiPrompt {
                        generation,
                        mode,
                        text,
                        target_lang,
                        grounded_context,
                        citations,
                        rag_notice,
                        provider,
                        api_key,
                        can_replace,
                        cancel,
                    } => {
                        self.spawn_ai_prompt(AiPromptTask {
                            generation,
                            mode,
                            text,
                            target_lang,
                            grounded_context,
                            citations,
                            rag_notice,
                            provider,
                            api_key,
                            can_replace,
                            cancel,
                        });
                    }
                    HostEffect::FetchAiModels { base_url, api_key } => {
                        self.spawn_fetch_ai_models(base_url, api_key);
                    }
                    HostEffect::TestAiProvider {
                        provider_name,
                        base_url,
                        model,
                        api_key,
                    } => {
                        self.spawn_test_ai_provider(provider_name, base_url, model, api_key);
                    }
                    HostEffect::RefreshCurrencyRates => self.spawn_currency_refresh(true),
                    HostEffect::RefreshBookmarks => self.spawn_bookmarks_refresh(),
                    HostEffect::RunScript {
                        entry,
                        argument,
                        selected_paths,
                    } => {
                        self.spawn_run_script(entry, argument, selected_paths);
                    }
                    HostEffect::PasteText { text, target_hwnd } => {
                        self.paste_text_into_target(&text, target_hwnd);
                    }
                    HostEffect::PasteClipboardItem { item, target_hwnd } => {
                        self.paste_clipboard_item_into_target(&item, target_hwnd);
                    }
                    HostEffect::CopyText {
                        text,
                        toast_message,
                    } => {
                        self.copy_text_with_toast(&text, toast_message);
                    }
                    HostEffect::CopyClipboardItem {
                        item,
                        toast_message,
                    } => {
                        self.copy_clipboard_item_with_toast(&item, toast_message);
                    }
                    HostEffect::ReplaceForegroundSelection { target_hwnd, text } => {
                        self.replace_foreground_selection(target_hwnd, &text);
                    }
                    HostEffect::PickFolderFor(target) => {
                        let is_zh = self.core.borrow().is_zh();
                        let title = if is_zh {
                            "选择文件夹"
                        } else {
                            "Select Folder"
                        };
                        if let Some(path) =
                            SettingsWindow::pick_folder_dialog(self.settings_window.hwnd(), title)
                        {
                            self.settings_window.send_to_ui(&HostToUi::PickedFolder {
                                target,
                                path: path.to_string_lossy().into_owned(),
                            });
                        }
                    }
                    HostEffect::PickFileForDiagnosis => {
                        let is_zh = self.core.borrow().is_zh();
                        let title = if is_zh {
                            "选择要诊断的文件"
                        } else {
                            "Select File to Diagnose"
                        };
                        if let Some(path) =
                            SettingsWindow::pick_file_dialog(self.settings_window.hwnd(), title)
                        {
                            self.spawn_diagnose_file(path);
                        }
                    }
                    HostEffect::PickMigrationImport => {
                        let locale = self.core.borrow().locale().to_string();
                        let title = crate::i18n::t(&locale, "migration.section_title");
                        if let Some(path) =
                            SettingsWindow::pick_file_dialog(self.settings_window.hwnd(), title)
                        {
                            match lumen::migrate::import_auto(&path) {
                                Ok(bundle) => {
                                    let total = bundle.snippets.len()
                                        + bundle.quicklinks.len()
                                        + bundle.folder_aliases.len()
                                        + bundle.scripts.len();
                                    if total == 0 {
                                        self.execute_effects(vec![toast_info(crate::i18n::t(
                                            &locale,
                                            "migration.confirm_empty",
                                        ))]);
                                    } else {
                                        let source_label = if bundle.source.trim().is_empty() {
                                            path.file_name()
                                                .map(|n| n.to_string_lossy().into_owned())
                                                .unwrap_or_else(|| "Lumen".to_string())
                                        } else {
                                            bundle.source.clone()
                                        };
                                        let confirm_title =
                                            crate::i18n::t(&locale, "migration.confirm_title");
                                        let confirm_body = crate::i18n::t_fmt(
                                            &locale,
                                            "migration.confirm_body",
                                            &[
                                                ("source", &source_label),
                                                ("snippets", &bundle.snippets.len().to_string()),
                                                (
                                                    "quicklinks",
                                                    &bundle.quicklinks.len().to_string(),
                                                ),
                                                (
                                                    "aliases",
                                                    &bundle.folder_aliases.len().to_string(),
                                                ),
                                                ("scripts", &bundle.scripts.len().to_string()),
                                            ],
                                        );
                                        let title_h = HSTRING::from(confirm_title);
                                        let body_h = HSTRING::from(confirm_body);
                                        let resp = unsafe {
                                            MessageBoxW(
                                                self.settings_window.hwnd(),
                                                &body_h,
                                                &title_h,
                                                MB_OKCANCEL | MB_ICONINFORMATION,
                                            )
                                        };
                                        if resp == IDOK {
                                            let follow = self.core.borrow_mut().handle_ui_message(
                                                UiToHost::ImportMigration {
                                                    path: Some(path.to_string_lossy().into_owned()),
                                                },
                                            );
                                            self.execute_effects(follow);
                                        }
                                    }
                                }
                                Err(err) => {
                                    let msg = crate::i18n::t_fmt(
                                        &locale,
                                        "migration.error_invalid",
                                        &[("reason", &err.to_string())],
                                    );
                                    self.execute_effects(vec![toast_error(msg)]);
                                }
                            }
                        }
                    }
                    HostEffect::PickMigrationExport => {
                        let locale = self.core.borrow().locale().to_string();
                        let title = crate::i18n::t(&locale, "migration.export_bundle");
                        if let Some(dir) =
                            SettingsWindow::pick_folder_dialog(self.settings_window.hwnd(), title)
                        {
                            let follow = self.core.borrow_mut().handle_ui_message(
                                UiToHost::ExportConfigBundle {
                                    path: Some(
                                        dir.join("lumen-config-bundle.json")
                                            .to_string_lossy()
                                            .into_owned(),
                                    ),
                                },
                            );
                            self.execute_effects(follow);
                        }
                    }
                    HostEffect::TriggerReindex => {
                        let engine = self.core.borrow().engine().clone();
                        let hwnd_raw = self.hwnd.get();
                        let pending = Arc::clone(&self.engine_event_pending);
                        engine.trigger_reindex(move |_| {
                            post_engine_event(&pending, hwnd_raw);
                        });
                    }
                    HostEffect::ApplyIndexScope(scope) => {
                        let engine = self.core.borrow().engine().clone();
                        let hwnd_raw = self.hwnd.get();
                        let pending = Arc::clone(&self.engine_event_pending);
                        if let Err(err) = engine.apply_scope_and_reindex(scope, move |_| {
                            post_engine_event(&pending, hwnd_raw);
                        }) {
                            self.send_toast(err.to_string(), true);
                        } else {
                            self.push_settings_snapshot();
                        }
                    }
                    HostEffect::RequestContentScopePreview(scope) => {
                        self.spawn_content_scope_preview(scope);
                    }
                    HostEffect::IndexExternalVolume(root) => {
                        let engine = self.core.borrow().engine().clone();
                        let hwnd_raw = self.hwnd.get();
                        let pending = Arc::clone(&self.engine_event_pending);
                        engine.index_external_volume(root, move |_| {
                            post_engine_event(&pending, hwnd_raw);
                        });
                    }
                    HostEffect::OpenDataDir(dir) => {
                        let _ = ensure_private_dir(&dir);
                        if let Err(err) =
                            perform_deferred_shell_action("open", &dir.to_string_lossy())
                        {
                            let is_zh = self.core.borrow().is_zh();
                            let msg = if is_zh {
                                format!("无法打开数据目录：{err}")
                            } else {
                                format!("Failed to open data folder: {err}")
                            };
                            self.send_toast(msg, true);
                        }
                    }
                    HostEffect::OpenUrl(url) => {
                        if let Err(err) = open_validated_url(&url) {
                            self.send_toast(err.to_string(), true);
                        }
                    }
                    HostEffect::StartGemmaDownload {
                        include_projector,
                        mirror,
                        cancel,
                    } => {
                        self.spawn_gemma_download(include_projector, &mirror, cancel);
                    }
                    HostEffect::TriggerGemmaIndex => {
                        self.spawn_gemma_index();
                    }
                    HostEffect::WarmGemmaSession => {
                        self.spawn_warm_gemma_session();
                    }
                    HostEffect::OpenGemmaDir(dir) => {
                        let _ = ensure_private_dir(&dir);
                        if let Err(err) =
                            perform_deferred_shell_action("open", &dir.to_string_lossy())
                        {
                            let is_zh = self.core.borrow().is_zh();
                            let msg = if is_zh {
                                format!("无法打开 Gemma 模型目录：{err}")
                            } else {
                                format!("Failed to open Gemma folder: {err}")
                            };
                            self.send_toast(msg, true);
                        }
                    }
                    HostEffect::TestLocalOpenAiEmbedding { url, model } => {
                        self.spawn_test_local_openai_embedding(url, model);
                    }
                    HostEffect::PickOfflineGemmaFile => {
                        let is_zh = self.core.borrow().is_zh();
                        let title = if is_zh {
                            "选择本地 Gemma 模型或运行时文件"
                        } else {
                            "Select Local Gemma Asset (.gguf / .zip)"
                        };
                        let picker = Win32OfflineGemmaDialog {
                            owner: self.settings_window.hwnd(),
                            title,
                        };
                        if let Some(src_path) = picker.pick_offline_gemma_file() {
                            let next = self.core.borrow_mut().begin_offline_gemma_import(src_path);
                            self.execute_effects(next);
                        }
                    }
                    HostEffect::ImportOfflineGemmaFile {
                        src_path,
                        gemma_home,
                    } => {
                        self.spawn_import_offline_gemma(src_path, gemma_home);
                    }
                    HostEffect::CheckForUpdates => {
                        self.spawn_check_for_updates();
                    }
                    HostEffect::DownloadVerifiedUpdate {
                        manifest,
                        dest_dir,
                        cancel,
                    } => {
                        self.spawn_download_verified_update(manifest, dest_dir, cancel);
                    }
                    HostEffect::LaunchVerifiedUpdate {
                        path,
                        expected_sha256,
                    } => match launch_verified_installer(&path, &expected_sha256) {
                        Ok(()) => {
                            self.quitting.set(true);
                            unsafe { PostQuitMessage(0) };
                        }
                        Err(err) => {
                            let is_zh = self.core.borrow().is_zh();
                            let msg = if is_zh {
                                format!("启动更新安装程序失败：{err}")
                            } else {
                                format!("Failed to launch verified update: {err}")
                            };
                            self.send_toast(msg, true);
                        }
                    },
                    HostEffect::ExecuteQuickSwitch {
                        dialog,
                        path,
                        is_dir,
                    } => {
                        self.execute_quick_switch_effect(&dialog, &path, is_dir);
                    }
                    HostEffect::StartPanelDrag => self.start_panel_drag(),
                    HostEffect::ResetPanelPosition => self.reset_panel_position(),
                    HostEffect::StartFileDrag { path } => self.start_file_drag(&path),
                }
            }
        }

        fn shutdown(&self) {
            if self.shutting_down.replace(true) {
                return;
            }
            self.shutdown_flag.store(true, Ordering::Release);
            self.pending_search.1.notify_all();
            self.pending_preview_render.1.notify_all();
            let hook_raw = self.win_event_hook.replace(0);
            if hook_raw != 0 {
                unsafe {
                    let _ = UnhookWinEvent(HWINEVENTHOOK(hook_raw as *mut core::ffi::c_void));
                }
            }
            {
                let mut core = self.core.borrow_mut();
                core.cancel_preview_hydration();
                core.cancel_preview_render();
                core.next_search_gen();
                core.cancel_ai_prompt();
                core.shutdown_agent_runtime();
                core.gemma_cancel.store(true, Ordering::Release);
                core.update_cancel.store(true, Ordering::Release);
            }
            self.tray.borrow_mut().remove();
            self.quicklook_hook.borrow_mut().uninstall();
            if let Some(mut hk) = self.hotkey.borrow_mut().take() {
                hk.unregister();
            }
            if let Some(mut wv) = self.floating_webview.borrow_mut().take() {
                wv.close();
            }
            if let Some(mut wv) = self.main_webview.borrow_mut().take() {
                wv.close();
            }
            if let Some(fh) = self.floating_hwnd() {
                unsafe {
                    let _ = DestroyWindow(fh);
                }
            }
            if let Some(mh) = self.main_hwnd() {
                unsafe {
                    let _ = KillTimer(Some(mh), DEVICE_CHANGE_TIMER_ID);
                    let _ = RemoveClipboardFormatListener(mh);
                    let _ = DestroyWindow(mh);
                }
            }
        }
    }

    fn format_tray_tooltip(status: &IndexStatusView, is_zh: bool) -> String {
        if status.indexing {
            if is_zh {
                "Lumen (正在索引…)".to_string()
            } else {
                "Lumen (Indexing...)".to_string()
            }
        } else if is_zh {
            format!("Lumen (已索引 {} 项)", status.total_items)
        } else {
            format!("Lumen ({} items)", status.total_items)
        }
    }

    pub fn run_desktop_shell(start_hidden: bool) -> Result<()> {
        let Some(_instance_guard) = SingleInstanceGuard::acquire()? else {
            if let Ok(existing) = unsafe { FindWindowW(MAIN_CLASS_NAME, MAIN_WINDOW_TITLE) }
                && !existing.0.is_null()
            {
                unsafe {
                    let _ =
                        PostMessageW(Some(existing), WM_APP_SHOW_EXISTING, WPARAM(0), LPARAM(0));
                }
            }
            return Ok(());
        };

        let _ = enable_per_monitor_dpi();
        let _ole = OleStaGuard::enter()?;

        let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None)? }.into();
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW)? };
        let app_icon_big = load_embedded_app_icon(false).unwrap_or_default();
        let app_icon_small = load_embedded_app_icon(true).unwrap_or_default();
        let dark_mode = is_dark_mode_enabled();
        let bg_color = if dark_mode {
            COLORREF(0x0018_1B1C)
        } else {
            COLORREF(0x00EC_F3F7)
        };
        let bg_brush = BrushGuard(unsafe { CreateSolidBrush(bg_color) });

        let main_cls = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(main_wnd_proc),
            hInstance: hinstance,
            hIcon: app_icon_big,
            hCursor: cursor,
            hbrBackground: bg_brush.0,
            lpszClassName: MAIN_CLASS_NAME,
            hIconSm: app_icon_small,
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&main_cls) } == 0 {
            return Err(windows::core::Error::from_thread().into());
        }

        let float_cls = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(floating_wnd_proc),
            hInstance: hinstance,
            hIcon: app_icon_big,
            hCursor: cursor,
            hbrBackground: bg_brush.0,
            lpszClassName: FLOATING_CLASS_NAME,
            hIconSm: app_icon_small,
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&float_cls) } == 0 {
            return Err(windows::core::Error::from_thread().into());
        }

        let settings_path = WinSettings::default_path();
        let settings = WinSettings::load(&settings_path).unwrap_or_default();
        let engine = EngineHandle::open(&crate::paths::database_path())?;
        let locale = settings.locale.clone().unwrap_or_else(detect_user_locale);
        let startup_bookmarks_enabled = settings.bookmarks_enabled;
        let startup_scripts_enabled = settings.scripts_enabled;
        let startup_scripts_folder = settings.scripts_folder.clone();

        let core = HostCore::new_deferred_discovery(
            engine.clone(),
            settings,
            settings_path,
            Box::new(crate::quick_switch::Win32DialogAdapter),
            dark_mode,
            locale,
        );
        let effective_dark = core.effective_dark_mode();

        let (inbound_tx, inbound_rx) = mpsc::channel();
        let (preview_tx, preview_rx) = mpsc::channel();
        let (search_tx, search_rx) = mpsc::channel();
        let (ai_tx, ai_rx) = mpsc::channel();
        let (agent_tx, agent_rx) = mpsc::channel();
        let (script_tx, script_rx) = mpsc::channel();
        let (aux_tx, aux_rx) = mpsc::channel();
        let user_data_dir = crate::webview::default_user_data_dir();

        let runtime = Rc::new(ShellRuntime {
            hwnd: Cell::new(0),
            floating_hwnd: Cell::new(0),
            floating_owner_hwnd: Cell::new(0),
            floating_showing: Cell::new(false),
            win_event_hook: Cell::new(0),
            quicklook_hook: RefCell::new(QuickLookHook::new()),
            core: RefCell::new(core),
            main_webview: RefCell::new(None),
            floating_webview: RefCell::new(None),
            settings_window: SettingsWindow::new(),
            agent_window: AgentWindow::new(),
            agent_rx,
            agent_tx,
            tray: RefCell::new(TrayController::new()),
            hotkey: RefCell::new(None),
            window_controller: RefCell::new(WindowController::new()),
            inbound_rx,
            inbound_tx: inbound_tx.clone(),
            preview_rx,
            preview_tx,
            search_rx,
            search_tx,
            pending_search: Arc::new((Mutex::new(None), Condvar::new())),
            pending_preview_render: Arc::new((Mutex::new(None), Condvar::new())),
            ai_rx,
            ai_tx,
            script_rx,
            script_tx,
            aux_rx,
            aux_tx,
            bookmarks_refreshing: Cell::new(false),
            currency_refreshing: Cell::new(false),
            gemma_warming: Cell::new(false),
            volumes_refreshing: Cell::new(false),
            settings_probes_refreshing: Cell::new(false),
            engine_event_pending: Arc::new(AtomicBool::new(false)),
            last_engine_indexing: Cell::new(false),
            last_bookmarks_refresh: Cell::new(None),
            last_inactive_hide_at: Cell::new(None),
            last_active_hotkey: Cell::new(None),
            user_data_dir: user_data_dir.clone(),
            dragging_panel: Cell::new(false),
            dragging_file: Cell::new(false),
            repositioning_panel: Cell::new(false),
            main_backdrop_active: Cell::new(false),
            shutting_down: Cell::new(false),
            quitting: Cell::new(false),
            shutdown_flag: Arc::new(AtomicBool::new(false)),
        });

        let runtime_ptr = Rc::as_ptr(&runtime) as *const core::ffi::c_void;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                MAIN_CLASS_NAME,
                MAIN_WINDOW_TITLE,
                WS_POPUP | WS_CLIPCHILDREN,
                0,
                0,
                PanelGeometry::DEFAULT_WIDTH,
                PanelGeometry::HEADER_HEIGHT + PanelGeometry::FOOTER_HEIGHT,
                None,
                None,
                Some(hinstance),
                Some(runtime_ptr),
            )?
        };
        runtime.hwnd.set(hwnd.0 as isize);
        let backdrop_active = apply_window_theme_and_corners(hwnd, effective_dark);
        runtime.main_backdrop_active.set(backdrop_active);
        runtime
            .core
            .borrow_mut()
            .set_backdrop_active(backdrop_active);

        let _ = unsafe { AddClipboardFormatListener(hwnd) };

        // Track non-Lumen/non-taskbar foreground windows so tray clicks retain Quick Switch & selection targets.
        let hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                None,
                Some(foreground_win_event_proc),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        if !hook.is_invalid() {
            runtime.win_event_hook.set(hook.0 as isize);
        }

        // Install system tray icon and global hotkey.
        runtime.tray.borrow_mut().install(hwnd, WM_APP_TRAY)?;
        {
            let is_zh = runtime.core.borrow().is_zh();
            let idx_status = runtime.core.borrow().engine().cached_status();
            let tip = format_tray_tooltip(&idx_status, is_zh);
            runtime.tray.borrow().update_tooltip(&tip);
        }
        let hotkey_cfg = runtime.core.borrow().hotkey_config();
        runtime.register_hotkey(hotkey_cfg);
        if runtime.core.borrow().settings().explorer_quicklook_enabled {
            runtime.sync_quicklook_hook(true);
        }

        // Embed locked-down WebView2 UI surface; show native MessageBoxW if WebView2 init fails.
        let registry = runtime.core.borrow().preview_registry();
        let webview_host = match WebViewHost::create(WebViewConfig {
            parent_hwnd: hwnd,
            user_data_dir,
            initial_url: UI_ORIGIN.to_string(),
            enable_web_messages: true,
            transparent_background: backdrop_active,
            registry,
            inbound_tx,
            notify_msg: WM_APP_WEB_MESSAGE,
        })
        .context("create launcher WebView2 host")
        {
            Ok(host) => host,
            Err(err) => {
                let is_zh = runtime.core.borrow().is_zh();
                show_fatal_error_dialog(Some(hwnd), is_zh, &err);
                runtime.shutdown();
                return Err(err);
            }
        };
        *runtime.main_webview.borrow_mut() = Some(webview_host);

        // Start persistent Lane 2 search worker and async preview worker.
        runtime.spawn_search_worker();
        runtime.spawn_preview_worker();

        // Start in-process background scanner + watcher notifying UI thread via coalesced PostMessageW.
        let hwnd_raw = hwnd.0 as isize;
        {
            let pending = Arc::clone(&runtime.engine_event_pending);
            engine.ensure_background_watch(move |_event: EngineEvent| {
                post_engine_event(&pending, hwnd_raw);
            });
        }

        // Discover apps, bookmarks, scripts, and initial settings probes off the UI thread.
        {
            let tx = runtime.aux_tx.clone();
            let stop = Arc::clone(&runtime.shutdown_flag);
            let startup_engine = engine.clone();
            let gemma_home_dir = runtime.core.borrow().gemma_home_dir();
            let _ = std::thread::Builder::new()
                .name("lumen-win-startup".to_string())
                .spawn(move || {
                    let _com = ComStaGuard::enter().ok();
                    if stop.load(Ordering::Acquire) {
                        return;
                    }
                    let apps = AppCatalog::discover();
                    if stop.load(Ordering::Acquire) {
                        return;
                    }
                    let _ = tx.send(AuxHostEvent::AppsDiscovered(apps));
                    post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);

                    if startup_bookmarks_enabled && !stop.load(Ordering::Acquire) {
                        let mut lib = BookmarkLibrary::new(true);
                        lib.refresh_if_needed();
                        if !stop.load(Ordering::Acquire) {
                            let _ = tx.send(AuxHostEvent::BookmarksUpdated(lib));
                            post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                        }
                    }

                    if startup_scripts_enabled && !stop.load(Ordering::Acquire) {
                        let scripts = ScriptCatalog::scan(startup_scripts_folder.as_deref());
                        if !stop.load(Ordering::Acquire) {
                            let _ = tx.send(AuxHostEvent::ScriptsLoaded(scripts));
                            post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                        }
                    }

                    if !stop.load(Ordering::Acquire) {
                        let mft_volumes = detect_ntfs_volumes();
                        let ocr_languages = lumen::available_ocr_languages();
                        let gemma_home = inspect_gemma_home(&gemma_home_dir);
                        let gemma_counts = startup_engine.gemma_coverage_counts();
                        let external_volumes = startup_engine.list_external_volumes();
                        let _ = startup_engine.refresh_cached_scope_view();
                        let _ = tx.send(AuxHostEvent::SettingsProbesReady {
                            mft_volumes,
                            ocr_languages,
                            gemma_home,
                            gemma_counts,
                            external_volumes,
                        });
                        post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                    }
                });
        }

        // Show panel initially unless launched with `--background` / `--hidden`.
        if !start_hidden {
            runtime.show_panel();
        }

        // Schedule a single delayed (~5s) silent update check when `auto_check_updates` is enabled.
        let (auto_check_updates, update_channel) = {
            let core = runtime.core.borrow();
            let s = core.settings();
            (s.auto_check_updates, s.update_channel)
        };
        if auto_check_updates {
            let tx = runtime.aux_tx.clone();
            let stop = Arc::clone(&runtime.shutdown_flag);
            let _ = std::thread::Builder::new()
                .name("lumen-win-auto-update".to_string())
                .spawn(move || {
                    for _ in 0..50 {
                        if stop.load(Ordering::Acquire) {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    if stop.load(Ordering::Acquire) {
                        return;
                    }
                    let outcome = check_for_updates_for_channel(
                        None,
                        env!("CARGO_PKG_VERSION"),
                        update_channel,
                        false,
                    );
                    let _ = tx.send(AuxHostEvent::AutoUpdateCheckCompleted(outcome));
                    post_wakeup(hwnd_raw, WM_APP_AUX_EVENT);
                });
        }

        let mut msg = MSG::default();
        while unsafe { GetMessageW(&mut msg, None, 0, 0).as_bool() } {
            if msg.message == WM_KEYDOWN
                && (msg.wParam.0 == VK_UP.0 as usize || msg.wParam.0 == VK_DOWN.0 as usize)
                && let Some(fh) = runtime.floating_hwnd()
                && (msg.hwnd == fh || unsafe { IsChild(fh, msg.hwnd).as_bool() })
                && !runtime
                    .core
                    .try_borrow()
                    .map(|c| c.floating_preview_from_explorer())
                    .unwrap_or(false)
                && unsafe {
                    GetAsyncKeyState(i32::from(VK_CONTROL.0)) >= 0
                        && GetAsyncKeyState(i32::from(VK_MENU.0)) >= 0
                        && GetAsyncKeyState(i32::from(VK_SHIFT.0)) >= 0
                }
            {
                let delta = if msg.wParam.0 == VK_UP.0 as usize {
                    -1
                } else {
                    1
                };
                runtime
                    .core
                    .borrow_mut()
                    .set_settings_window_visible(runtime.settings_window.is_visible());
                let effects = runtime
                    .core
                    .borrow_mut()
                    .handle_ui_message(UiToHost::MoveSelection { delta });
                runtime.execute_effects(effects);
                continue;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        runtime.shutdown();
        Ok(())
    }

    unsafe extern "system" fn main_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_NCCREATE {
            let cs = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            }
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }

        let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const ShellRuntime;
        if ptr.is_null() {
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
        unsafe { Rc::increment_strong_count(ptr) };
        let runtime = unsafe { Rc::from_raw(ptr) };

        let result = handle_main_message(&runtime, hwnd, msg, wparam, lparam);

        if msg == WM_NCDESTROY {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            runtime.hwnd.set(0);
        }
        result
    }

    fn handle_main_message(
        runtime: &Rc<ShellRuntime>,
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_HOTKEY => {
                if wparam.0 == HOTKEY_ID as usize {
                    runtime.toggle_panel();
                }
                LRESULT(0)
            }
            WM_CLIPBOARDUPDATE => {
                runtime.handle_clipboard_update();
                LRESULT(0)
            }
            WM_APP_SHOW_EXISTING => {
                runtime.show_panel();
                LRESULT(0)
            }
            WM_APP_TRAY => {
                let event = (lparam.0 as u32) & 0xFFFF;
                if event == WM_RBUTTONUP {
                    runtime.last_inactive_hide_at.set(None);
                } else if event == WM_LBUTTONUP || event == TRAY_NIN_SELECT {
                    if let Some(hidden_at) = runtime.last_inactive_hide_at.get()
                        && hidden_at.elapsed() <= Duration::from_millis(250)
                    {
                        runtime.last_inactive_hide_at.set(None);
                        return LRESULT(0);
                    }
                    runtime.last_inactive_hide_at.set(None);
                    if event == TRAY_NIN_SELECT {
                        runtime.show_panel();
                        return LRESULT(0);
                    }
                }
                let tray_state = {
                    let core = runtime.core.borrow();
                    let idx_status = core.engine().cached_status();
                    let mut st =
                        build_tray_menu_state(core.is_zh(), &idx_status, core.update_status());
                    st.locale = Some(core.locale().to_string());
                    st
                };
                runtime
                    .tray
                    .borrow()
                    .handle_callback_with_state(hwnd, lparam, &tray_state);
                LRESULT(0)
            }
            WM_APP_QUICKLOOK_TRIGGER => {
                let fg_hwnd = wparam.0 as isize;
                let active_tab_hwnd = lparam.0;
                let floating_visible = runtime
                    .floating_hwnd()
                    .is_some_and(|fh| unsafe { IsWindowVisible(fh).as_bool() });
                let from_explorer = runtime
                    .core
                    .try_borrow()
                    .map(|c| c.floating_preview_from_explorer())
                    .unwrap_or(false);
                if floating_visible && from_explorer {
                    runtime.hide_floating_preview(true);
                    return LRESULT(0);
                }
                if fg_hwnd == 0 {
                    return LRESULT(0);
                }
                let Some(path) = resolve_quicklook_selected_path_for_tab(fg_hwnd, active_tab_hwnd)
                else {
                    return LRESULT(0);
                };
                runtime.floating_owner_hwnd.set(fg_hwnd);
                let effects = runtime
                    .core
                    .borrow_mut()
                    .open_explorer_quicklook_preview(path.to_string_lossy().into_owned());
                runtime.execute_effects(effects);
                LRESULT(0)
            }
            WM_APP_WEB_MESSAGE => {
                runtime.drain_inbound_messages();
                LRESULT(0)
            }
            WM_APP_PREVIEW_EVENT => {
                runtime.drain_preview_events();
                LRESULT(0)
            }
            WM_APP_AI_EVENT => {
                runtime.drain_ai_events();
                LRESULT(0)
            }
            WM_APP_AGENT_EVENT => {
                runtime.drain_agent_events();
                LRESULT(0)
            }
            WM_APP_SCRIPT_EVENT => {
                runtime.drain_script_events();
                LRESULT(0)
            }
            WM_APP_AUX_EVENT => {
                runtime.drain_aux_events();
                LRESULT(0)
            }
            WM_APP_SEARCH_EVENT => {
                runtime.drain_search_events();
                LRESULT(0)
            }
            WM_APP_ENGINE_EVENT => {
                runtime.engine_event_pending.store(false, Ordering::Release);
                let idx_status = runtime.core.borrow().engine().cached_status();
                let is_zh = runtime.core.borrow().is_zh();
                let tip = format_tray_tooltip(&idx_status, is_zh);
                runtime.tray.borrow().update_tooltip(&tip);

                if runtime.settings_window.is_visible() {
                    let (semantic_chunks, image_vectors) = {
                        let mut core = runtime.core.borrow_mut();
                        let sem = idx_status
                            .semantic_coverage
                            .as_ref()
                            .map(|c| c.embedded_chunks)
                            .unwrap_or(core.cached_gemma_counts.0);
                        let img = idx_status
                            .image_coverage
                            .as_ref()
                            .map(|c| c.vectors)
                            .unwrap_or(core.cached_gemma_counts.1);
                        core.cached_gemma_counts = (sem, img);
                        (sem, img)
                    };
                    runtime
                        .settings_window
                        .send_to_ui(&HostToUi::IndexStatusUpdate {
                            index_status: idx_status.clone(),
                            semantic_chunks,
                            image_vectors,
                        });
                }

                let main_visible = runtime
                    .main_hwnd()
                    .is_some_and(|mh| unsafe { IsWindowVisible(mh).as_bool() });
                if main_visible {
                    if !idx_status.indexing {
                        runtime.core.borrow_mut().refresh_results();
                    }
                    let msg = runtime.core.borrow().state_update_message();
                    runtime.send_to_ui(msg);
                }

                let was_indexing = runtime.last_engine_indexing.replace(idx_status.indexing);
                if was_indexing && !idx_status.indexing {
                    if runtime.settings_window.is_visible() {
                        runtime.push_settings_snapshot();
                    }
                    runtime.spawn_refresh_settings_probes();
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                let cmd = (wparam.0 & 0xFFFF) as u16;
                match cmd {
                    CMD_TRAY_SHOW => runtime.show_panel(),
                    CMD_TRAY_TRANSLATE => {
                        runtime.show_panel();
                        let effects =
                            runtime
                                .core
                                .borrow_mut()
                                .handle_ui_message(UiToHost::QueryChanged {
                                    query: "tr ".to_string(),
                                    scope_stack: Vec::new(),
                                    mode: None,
                                });
                        runtime.execute_effects(effects);
                    }
                    CMD_TRAY_SETTINGS => runtime.open_settings_window(None),
                    CMD_TRAY_CHECK_UPDATES => {
                        runtime.open_settings_window(Some("about"));
                        let effects = runtime
                            .core
                            .borrow_mut()
                            .handle_ui_message(UiToHost::CheckForUpdates);
                        runtime.execute_effects(effects);
                    }
                    CMD_TRAY_REINDEX => {
                        let engine = runtime.core.borrow().engine().clone();
                        let hwnd_raw = hwnd.0 as isize;
                        let pending = Arc::clone(&runtime.engine_event_pending);
                        engine.trigger_reindex(move |_| {
                            post_engine_event(&pending, hwnd_raw);
                        });
                    }
                    CMD_TRAY_QUIT => {
                        runtime.quitting.set(true);
                        runtime.shutdown();
                        unsafe { PostQuitMessage(0) };
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_IME_STARTCOMPOSITION => {
                if let Ok(mut core) = runtime.core.try_borrow_mut() {
                    core.set_ime_composing(true);
                }
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_IME_ENDCOMPOSITION => {
                if let Ok(mut core) = runtime.core.try_borrow_mut() {
                    core.set_ime_composing(false);
                }
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_ERASEBKGND => {
                let hdc = HDC(wparam.0 as *mut core::ffi::c_void);
                let mut rect = RECT::default();
                unsafe {
                    let _ = GetClientRect(hwnd, &mut rect);
                }
                if runtime.main_backdrop_active.get() {
                    let black = HBRUSH(unsafe { GetStockObject(BLACK_BRUSH) }.0);
                    unsafe {
                        let _ = FillRect(hdc, &rect, black);
                    }
                } else {
                    let dark = runtime
                        .core
                        .try_borrow()
                        .map(|c| c.effective_dark_mode())
                        .unwrap_or(false);
                    let color = if dark {
                        COLORREF(0x0018_1B1C)
                    } else {
                        COLORREF(0x00EC_F3F7)
                    };
                    let brush = BrushGuard(unsafe { CreateSolidBrush(color) });
                    unsafe {
                        let _ = FillRect(hdc, &rect, brush.0);
                    }
                }
                LRESULT(1)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                unsafe {
                    let hdc = BeginPaint(hwnd, &mut ps);
                    if !hdc.is_invalid() && runtime.main_backdrop_active.get() {
                        let black = HBRUSH(GetStockObject(BLACK_BRUSH).0);
                        let _ = FillRect(hdc, &ps.rcPaint, black);
                    }
                    let _ = EndPaint(hwnd, &ps);
                }
                LRESULT(0)
            }
            WM_ACTIVATE => {
                let state = (wparam.0 & 0xFFFF) as u32;
                if state == WA_INACTIVE {
                    let ime_composing = runtime
                        .core
                        .try_borrow()
                        .map(|core| core.ime_composing())
                        .unwrap_or(false);
                    let other = HWND(lparam.0 as *mut core::ffi::c_void);
                    if !ime_composing
                        && !runtime.dragging_panel.get()
                        && !runtime.dragging_file.get()
                        && !runtime.is_main_or_floating_family(other)
                    {
                        if unsafe { IsWindowVisible(hwnd).as_bool() } {
                            runtime.last_inactive_hide_at.set(Some(Instant::now()));
                        }
                        runtime.hide_panel();
                    }
                }
                LRESULT(0)
            }
            WM_DPICHANGED => {
                if !runtime.repositioning_panel.get() {
                    if lparam.0 != 0 {
                        let suggested = unsafe { &*(lparam.0 as *const RECT) };
                        let (_key, work, _dpi) = window_monitor_info_and_dpi(hwnd);
                        let avail_w = (work.2 - work.0).max(320);
                        let avail_h = (work.3 - work.1).max(240);
                        let w = (suggested.right - suggested.left).clamp(320, avail_w);
                        let h = (suggested.bottom - suggested.top).clamp(100, avail_h);
                        let x = suggested.left.clamp(work.0, (work.2 - w).max(work.0));
                        let y = suggested.top.clamp(work.1, (work.3 - h).max(work.1));
                        unsafe {
                            let _ =
                                SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
                        }
                        if let Some(wv) = runtime.main_webview.borrow().as_ref() {
                            let _ = wv.resize(w, h);
                        }
                    } else {
                        let new_dpi = ((wparam.0 >> 16) as u32).max(96);
                        let (_key, work, _mon_dpi) = window_monitor_info_and_dpi(hwnd);
                        let logical = runtime.core.borrow().current_logical_size();
                        let (x, y, w, h) = compute_panel_window_rect(work, logical, new_dpi);
                        unsafe {
                            let _ =
                                SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
                        }
                        if let Some(wv) = runtime.main_webview.borrow().as_ref() {
                            let _ = wv.resize(w, h);
                        }
                    }
                }
                LRESULT(0)
            }
            WM_SETFOCUS => {
                if let Some(wv) = runtime.main_webview.borrow().as_ref() {
                    let _ = wv.focus();
                }
                LRESULT(0)
            }
            WM_SIZE => {
                let mut rect = RECT::default();
                unsafe {
                    let _ = GetClientRect(hwnd, &mut rect);
                }
                if let Some(wv) = runtime.main_webview.borrow().as_ref() {
                    let _ = wv.resize(rect.right.max(1), rect.bottom.max(1));
                }
                LRESULT(0)
            }
            WM_DEVICECHANGE => {
                let event = wparam.0 as u32;
                if matches!(
                    event,
                    DBT_DEVICEARRIVAL | DBT_DEVICEREMOVECOMPLETE | DBT_DEVNODES_CHANGED
                ) {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), DEVICE_CHANGE_TIMER_ID);
                        let _ = SetTimer(
                            Some(hwnd),
                            DEVICE_CHANGE_TIMER_ID,
                            DEVICE_CHANGE_DEBOUNCE_MS,
                            None,
                        );
                    }
                }
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_TIMER => {
                if wparam.0 == DEVICE_CHANGE_TIMER_ID {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), DEVICE_CHANGE_TIMER_ID);
                    }
                    runtime.spawn_refresh_external_volumes();
                    return LRESULT(0);
                }
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_POWERBROADCAST => {
                if wparam.0 == PBT_APMPOWERSTATUSCHANGE
                    && let Ok(core) = runtime.core.try_borrow()
                {
                    let engine = core.engine().clone();
                    drop(core);
                    engine.handle_power_status_changed();
                }
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_SETTINGCHANGE => {
                let sys_dark = is_dark_mode_enabled();
                let effective_dark = runtime.core.try_borrow_mut().ok().map(|mut core| {
                    core.set_dark_mode(sys_dark);
                    core.effective_dark_mode()
                });
                if let Some(effective_dark) = effective_dark {
                    let main_backdrop = apply_window_theme_and_corners(hwnd, effective_dark);
                    runtime.main_backdrop_active.set(main_backdrop);
                    if let Some(wv) = runtime.main_webview.borrow().as_ref() {
                        wv.set_transparent_background(main_backdrop);
                    }
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, true);
                    }
                    if let Some(fh) = runtime.floating_hwnd() {
                        apply_window_corners_and_dark_mode(fh, effective_dark);
                    }
                    runtime.settings_window.set_dark_mode(effective_dark);
                    let settings_backdrop = runtime.settings_window.is_backdrop_active();
                    let msg = if let Ok(mut core) = runtime.core.try_borrow_mut() {
                        core.set_backdrop_active(main_backdrop);
                        core.set_settings_backdrop_active(settings_backdrop);
                        Some(core.state_update_message())
                    } else {
                        None
                    };
                    if let Some(msg) = msg {
                        runtime.send_to_ui(msg);
                    }
                    runtime.push_settings_snapshot();
                }
                LRESULT(0)
            }
            WM_QUERYENDSESSION => LRESULT(1),
            WM_ENDSESSION => {
                if wparam.0 != 0 {
                    runtime.quitting.set(true);
                    runtime.shutdown();
                    unsafe { PostQuitMessage(0) };
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                let is_visible = unsafe { IsWindowVisible(hwnd).as_bool() };
                let is_fg = unsafe { GetForegroundWindow() } == hwnd;
                if runtime.quitting.get() || !is_visible || !is_fg {
                    runtime.quitting.set(true);
                    runtime.shutdown();
                    unsafe { PostQuitMessage(0) };
                } else {
                    runtime.hide_panel();
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                let _ = unsafe { RemoveClipboardFormatListener(hwnd) };
                runtime.tray.borrow_mut().remove();
                runtime.quicklook_hook.borrow_mut().uninstall();
                if let Some(mut hk) = runtime.hotkey.borrow_mut().take() {
                    hk.unregister();
                }
                unsafe { PostQuitMessage(0) };
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    unsafe extern "system" fn floating_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_NCCREATE {
            let cs = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            }
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }

        let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const ShellRuntime;
        if ptr.is_null() {
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
        unsafe { Rc::increment_strong_count(ptr) };
        let runtime = unsafe { Rc::from_raw(ptr) };

        match msg {
            WM_ACTIVATE => {
                let state = (wparam.0 & 0xFFFF) as u32;
                if state == WA_INACTIVE {
                    let other = HWND(lparam.0 as *mut core::ffi::c_void);
                    let ime_composing = runtime
                        .core
                        .try_borrow()
                        .map(|c| c.ime_composing())
                        .unwrap_or(false);
                    let fg = unsafe { GetForegroundWindow() };
                    let stays_internal = runtime.is_main_or_floating_family(other)
                        || runtime.is_main_or_floating_family(fg);
                    if !ime_composing && !stays_internal && !runtime.floating_showing.get() {
                        let from_explorer = runtime
                            .core
                            .try_borrow()
                            .map(|c| c.floating_preview_from_explorer())
                            .unwrap_or(false);
                        let main_visible = runtime
                            .main_hwnd()
                            .is_some_and(|mh| unsafe { IsWindowVisible(mh).as_bool() });
                        if from_explorer && !main_visible {
                            runtime.hide_floating_preview(false);
                        } else {
                            runtime.hide_panel();
                        }
                    }
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let from_explorer = runtime
                    .core
                    .try_borrow()
                    .map(|c| c.floating_preview_from_explorer())
                    .unwrap_or(false);
                if !from_explorer
                    && (wparam.0 == VK_UP.0 as usize || wparam.0 == VK_DOWN.0 as usize)
                {
                    let delta = if wparam.0 == VK_UP.0 as usize { -1 } else { 1 };
                    runtime
                        .core
                        .borrow_mut()
                        .set_settings_window_visible(runtime.settings_window.is_visible());
                    let effects = runtime
                        .core
                        .borrow_mut()
                        .handle_ui_message(UiToHost::MoveSelection { delta });
                    runtime.execute_effects(effects);
                    return LRESULT(0);
                }
                if wparam.0 == VK_ESCAPE.0 as usize
                    || (from_explorer && wparam.0 == VK_SPACE.0 as usize)
                {
                    runtime.hide_floating_preview(true);
                    return LRESULT(0);
                }
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_DPICHANGED => {
                if lparam.0 != 0 {
                    let suggested = unsafe { &*(lparam.0 as *const RECT) };
                    let w = (suggested.right - suggested.left).max(320);
                    let h = (suggested.bottom - suggested.top).max(240);
                    unsafe {
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            suggested.left,
                            suggested.top,
                            w,
                            h,
                            SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                    let mut client = RECT::default();
                    unsafe {
                        let _ = GetClientRect(hwnd, &mut client);
                    }
                    if let Some(wv) = runtime.floating_webview.borrow().as_ref() {
                        let _ = wv.resize(client.right.max(1), client.bottom.max(1));
                    }
                }
                LRESULT(0)
            }
            WM_SIZE => {
                let mut rect = RECT::default();
                unsafe {
                    let _ = GetClientRect(hwnd, &mut rect);
                }
                if let Some(wv) = runtime.floating_webview.borrow().as_ref() {
                    let _ = wv.resize(rect.right.max(1), rect.bottom.max(1));
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                runtime.hide_floating_preview(true);
                LRESULT(0)
            }
            WM_APP_WEB_MESSAGE => {
                runtime.drain_inbound_messages();
                LRESULT(0)
            }
            WM_NCDESTROY => {
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                }
                runtime.floating_hwnd.set(0);
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }
}

#[derive(Serialize)]
struct SmokeReport {
    ok: bool,
    platform: &'static str,
    app_version: String,
    dpi_and_geometry: serde_json::Value,
    hotkey: serde_json::Value,
    app_catalog: serde_json::Value,
    engine_and_search: serde_json::Value,
    preview: serde_json::Value,
    webview_lockdown: serde_json::Value,
    quick_switch: serde_json::Value,
    embedded_icon_ok: bool,
    file_icon_ok: bool,
    settings_snapshot_ok: bool,
    onedrive_passive_zero_hydration: bool,
    hydration_cancel_state_machine_ok: bool,
    uia_password_blocked_ok: bool,
    clipboard_freshness_and_sensitivity_ok: bool,
    snippets_dacl_and_non_recursive_ok: bool,
    window_ratio_and_uipi_ok: bool,
    fx_offline_31_currencies_ok: bool,
    bookmarks_incremental_ok: bool,
    translation_loopback_sse_ok: bool,
    ocr_languages: Vec<String>,
    ocr_roundtrip_ok: bool,
    wic_thumbnail_ok: bool,
    gemma_vulkan_available: bool,
    gemma_gpu_name: Option<String>,
    gemma_avx2_available: bool,
    gemma_backend: String,
    mft_ntfs_volumes: usize,
    mft_fallback_ok: bool,
    updater_sha256_ok: bool,
}

struct SmokeTempDir(PathBuf);
impl Drop for SmokeTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn create_smoke_temp_dir() -> Result<SmokeTempDir> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("lumen-win-smoke-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir)?;
    let dir = fs::canonicalize(&dir).unwrap_or(dir);
    Ok(SmokeTempDir(dir))
}

#[derive(Default)]
struct SmokeMockDialog {
    switched: Mutex<Vec<(DialogKind, String, bool)>>,
}

impl DialogAdapter for SmokeMockDialog {
    fn active_dialog(&self) -> Option<DialogContext> {
        Some(DialogContext {
            hwnd: 0x1234,
            process_id: 4242,
            app_name: "Notepad".to_string(),
            kind: DialogKind::Save,
        })
    }

    fn switch_folder(&self, dialog: &DialogContext, folder: &Path) -> Result<SwitchOutcome> {
        self.switched
            .lock()
            .unwrap()
            .push((dialog.kind, folder.display().to_string(), true));
        Ok(SwitchOutcome::Switched)
    }

    fn select_file(&self, dialog: &DialogContext, file: &Path) -> Result<SwitchOutcome> {
        self.switched
            .lock()
            .unwrap()
            .push((dialog.kind, file.display().to_string(), false));
        Ok(SwitchOutcome::Switched)
    }
}

fn run_smoke(onedrive_sample: Option<&Path>) -> Result<()> {
    run_smoke_with(onedrive_sample, cfg!(windows))
}

fn run_smoke_with(onedrive_sample: Option<&Path>, require_placeholder: bool) -> Result<()> {
    let temp = create_smoke_temp_dir()?;

    // 1. Per-monitor DPI awareness + monitor work-area geometry check.
    let default_size = PanelGeometry::compute_size(&[], &OverlayState::None, false, true);
    assert_eq!(default_size.0, PanelGeometry::DEFAULT_WIDTH);
    let preview_size = PanelGeometry::compute_size(
        &[],
        &OverlayState::InlinePreview {
            path: "sample.md".to_string(),
        },
        false,
        false,
    );
    assert_eq!(preview_size.0, PanelGeometry::PREVIEW_WIDTH);

    let dpi_and_geometry = {
        #[cfg(windows)]
        {
            let dpi_set = windows_host::enable_per_monitor_dpi();
            let work = windows_host::cursor_monitor_work_area();
            if work.2 <= work.0 || work.3 <= work.1 {
                anyhow::bail!("invalid monitor work area: {work:?}");
            }
            let rect = compute_panel_window_rect(work, default_size, 144);
            if rect.0 < work.0 || rect.1 < work.1 || rect.2 <= 0 || rect.3 <= 0 {
                anyhow::bail!("panel rect outside monitor work area: {rect:?} vs {work:?}");
            }
            serde_json::json!({
                "ok": true,
                "per_monitor_v2_set_here": dpi_set,
                "work_area": [work.0, work.1, work.2, work.3],
                "scaled_panel_rect_144dpi": [rect.0, rect.1, rect.2, rect.3],
            })
        }
        #[cfg(not(windows))]
        {
            let rect = compute_panel_window_rect((0, 0, 1920, 1080), default_size, 144);
            assert!(rect.2 > default_size.0);
            serde_json::json!({
                "ok": true,
                "platform_note": "Win32 SetProcessDpiAwarenessContext skipped on non-Windows",
                "scaled_panel_rect_144dpi": [rect.0, rect.1, rect.2, rect.3],
            })
        }
    };

    // 2. Global hotkey parsing & Win32 RegisterHotKey/UnregisterHotKey roundtrip.
    let parsed_alt = HotKeyConfig::parse("Alt+Space").context("parse Alt+Space")?;
    let parsed_ctrl_shift =
        HotKeyConfig::parse("Ctrl+Shift+Space").context("parse Ctrl+Shift+Space")?;
    let hotkey = {
        #[cfg(windows)]
        {
            use crate::hotkey::HotKeyRegistration;
            use windows::Win32::Foundation::ERROR_REQUIRES_INTERACTIVE_WINDOWSTATION;
            use windows::Win32::UI::Input::KeyboardAndMouse::{
                HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
            };

            let default_reg = HotKeyRegistration::register(None, 0x4C56, parsed_alt);
            let default_status = default_reg.status().clone();
            drop(default_reg);

            // Find an unused ephemeral combo so smoke never fails merely because Alt+Space is held.
            let mut roundtrip_ok = false;
            let mut roundtrip_shortcut = String::new();
            for (idx, spec) in [
                "Ctrl+Shift+Alt+F12",
                "Ctrl+Shift+Alt+F11",
                "Ctrl+Shift+Alt+F10",
            ]
            .iter()
            .enumerate()
            {
                let cfg = HotKeyConfig::parse(spec).unwrap();
                let mut reg = HotKeyRegistration::register(None, 0x4C60 + idx as i32, cfg);
                if reg.status().active {
                    roundtrip_shortcut = reg.status().shortcut.clone();
                    reg.unregister();
                    roundtrip_ok = true;
                    break;
                }
            }

            let mut skipped_session0 = false;
            if !roundtrip_ok {
                let probe_cfg = HotKeyConfig::parse("Ctrl+Shift+Alt+F9").unwrap_or(parsed_alt);
                let probe = unsafe {
                    RegisterHotKey(
                        None,
                        0x4C6F,
                        HOT_KEY_MODIFIERS(probe_cfg.modifiers) | MOD_NOREPEAT,
                        probe_cfg.vk,
                    )
                };
                match probe {
                    Ok(()) => {
                        unsafe {
                            let _ = UnregisterHotKey(None, 0x4C6F);
                        }
                        roundtrip_ok = true;
                        roundtrip_shortcut = probe_cfg.format_shortcut();
                    }
                    Err(err)
                        if err.code()
                            == windows::core::HRESULT::from_win32(
                                ERROR_REQUIRES_INTERACTIVE_WINDOWSTATION.0,
                            ) =>
                    {
                        skipped_session0 = true;
                    }
                    Err(err) => {
                        anyhow::bail!(
                            "failed RegisterHotKey/UnregisterHotKey roundtrip on all ephemeral keys: {err}"
                        );
                    }
                }
            }

            if skipped_session0 {
                serde_json::json!({
                    "ok": true,
                    "interactive_session": false,
                    "skipped_session0": true,
                    "parsed": [parsed_alt.format_shortcut(), parsed_ctrl_shift.format_shortcut()],
                    "default_alt_space": {
                        "active": default_status.active,
                        "conflict": default_status.conflict,
                    },
                })
            } else {
                serde_json::json!({
                    "ok": true,
                    "interactive_session": true,
                    "skipped_session0": false,
                    "parsed": [parsed_alt.format_shortcut(), parsed_ctrl_shift.format_shortcut()],
                    "default_alt_space": {
                        "active": default_status.active,
                        "conflict": default_status.conflict,
                    },
                    "ephemeral_roundtrip": {
                        "active": roundtrip_ok,
                        "shortcut": roundtrip_shortcut,
                    }
                })
            }
        }
        #[cfg(not(windows))]
        {
            serde_json::json!({
                "ok": true,
                "parsed": [parsed_alt.format_shortcut(), parsed_ctrl_shift.format_shortcut()],
                "platform_note": "Win32 RegisterHotKey skipped on non-Windows",
            })
        }
    };

    // 3. Installed applications catalog check.
    let catalog = AppCatalog::discover();
    let app_count = catalog.entries().len();
    #[cfg(windows)]
    if app_count == 0 {
        anyhow::bail!("AppCatalog::discover() returned 0 apps on Windows");
    }
    let app_catalog = serde_json::json!({
        "ok": true,
        "count": app_count,
        "stub": !cfg!(windows) && app_count == 0,
    });

    // 4. Temp scan + EngineHandle::search + calc::evaluate + evaluate_search check.
    let scan_root = temp.0.join("scan-root");
    fs::create_dir_all(&scan_root)?;
    let budget_file = scan_root.join("smoke-budget-2026.txt");
    fs::write(&budget_file, "Quarterly budget report\n")?;
    let db_path = temp.0.join("smoke.sqlite");
    let engine = EngineHandle::open(&db_path)?;
    let scan_stats = engine.index_directory(&scan_root, false)?;
    let hits = engine.search("budget", lumen::Mode::Name, 10)?;
    if !hits.iter().any(|h| h.name == "smoke-budget-2026.txt") {
        anyhow::bail!("EngineHandle::search missed scanned file smoke-budget-2026.txt");
    }

    let calc_eval = crate::calc::evaluate("2 + 3 * 4")
        .context("calc::evaluate(\"2 + 3 * 4\") returned None")?;
    if calc_eval.display != "14" {
        anyhow::bail!(
            "unexpected calc result for 2 + 3 * 4: {}",
            calc_eval.display
        );
    }
    let eval_rows = evaluate_search(
        &QueryState {
            query: "budget".to_string(),
            scope_stack: Vec::new(),
            mode: None,
        },
        &engine,
        &catalog,
        &WinSettings::default(),
    );
    if eval_rows.is_empty() {
        anyhow::bail!("evaluate_search returned 0 rows for scanned file 'budget'");
    }
    let engine_and_search = serde_json::json!({
        "ok": true,
        "scanned_items": scan_stats.items,
        "engine_hits": hits.len(),
        "calc_result": calc_eval.display,
        "evaluate_search_rows": eval_rows.len(),
    });

    // 5. Preview check: xlsx FFI + HTML XSS/CSP + PNG aspect + optional OneDrive zero-hydration check.
    let xlsx_bytes = build_minimal_smoke_xlsx()?;
    let xlsx_json =
        preview_xlsx_via_ffi(&xlsx_bytes).context("preview_xlsx_via_ffi returned None")?;
    if !xlsx_json.contains("Overview") || !xlsx_json.contains("Revenue") {
        anyhow::bail!("unexpected xlsx FFI preview JSON: {xlsx_json}");
    }

    let mut registry = PreviewResourceRegistry::new();
    let html_path = scan_root.join("malicious.html");
    fs::write(
        &html_path,
        r#"<html><body><script>alert(1)</script><img src="https://evil.invalid/p.png" onerror="alert(2)"><p>SafeBody</p></body></html>"#,
    )?;
    let html_outcome = render_preview(&html_path, None, &mut registry, 0);
    let PreviewOutcome::Ready(html_payload) = &html_outcome else {
        anyhow::bail!("expected Ready for HTML preview, got {html_outcome:?}");
    };
    let (_, html_bytes) = registry
        .get(&format!("doc/{}", html_payload.token))
        .or_else(|| registry.get(&html_payload.token))
        .context("HTML preview missing from PreviewResourceRegistry")?;
    let rendered = String::from_utf8_lossy(html_bytes);
    if rendered.contains("alert(1)") || rendered.contains("onerror=") {
        anyhow::bail!("HTML sanitizer leaked unsafe script/event handler");
    }
    if !rendered.contains("Content-Security-Policy") || !rendered.contains(&html_payload.csp_nonce)
    {
        anyhow::bail!("HTML preview missing per-render CSP nonce");
    }

    let png_path = scan_root.join("tall.png");
    fs::write(&png_path, build_minimal_png(16, 32))?;
    let png_outcome = render_preview(&png_path, None, &mut registry, 0);
    let PreviewOutcome::Ready(png_payload) = &png_outcome else {
        anyhow::bail!("expected Ready for PNG preview, got {png_outcome:?}");
    };
    if !(240..=560).contains(&png_payload.viewport_height) {
        anyhow::bail!(
            "PNG viewport_height {} outside expected 240..=560 range",
            png_payload.viewport_height
        );
    }

    let onedrive_json = if let Some(sample) = onedrive_sample {
        let meta_before = fs::symlink_metadata(sample).with_context(|| {
            format!("stat OneDrive sample before preview: {}", sample.display())
        })?;
        let attrs_before = read_win_attributes(sample);
        let outcome = render_preview(sample, None, &mut registry, 0);
        let meta_after = fs::symlink_metadata(sample)
            .with_context(|| format!("stat OneDrive sample after preview: {}", sample.display()))?;
        let attrs_after = read_win_attributes(sample);

        if meta_before.len() != meta_after.len()
            || meta_before.modified().ok() != meta_after.modified().ok()
            || attrs_before != attrs_after
        {
            anyhow::bail!(
                "OneDrive sample mutated during preview! attrs {:?}->{:?}, len {}->{}",
                attrs_before,
                attrs_after,
                meta_before.len(),
                meta_after.len()
            );
        }
        if require_placeholder {
            if !matches!(outcome, PreviewOutcome::Placeholder { .. }) {
                anyhow::bail!(
                    "expected PreviewOutcome::Placeholder for OneDrive sample {}, got {outcome:?}",
                    sample.display()
                );
            }
        } else if matches!(outcome, PreviewOutcome::Unavailable { .. }) {
            anyhow::bail!(
                "unexpected PreviewOutcome::Unavailable for sample {}, got {outcome:?}",
                sample.display()
            );
        }
        Some(serde_json::json!({
            "path": sample.display().to_string(),
            "attrs_before": attrs_before,
            "attrs_after": attrs_after,
            "outcome": format!("{outcome:?}"),
        }))
    } else {
        None
    };

    let preview = serde_json::json!({
        "ok": true,
        "xlsx_ffi": true,
        "html_csp_nonce": html_payload.csp_nonce,
        "png_viewport_height": png_payload.viewport_height,
        "onedrive_sample": onedrive_json,
    });

    // 6. WebView2 URL lockdown + gateway + runtime environment check.
    if !is_allowed_webview_url(UI_ORIGIN)
        || !is_allowed_webview_url(&format!("{PREVIEW_ORIGIN}/doc/tok"))
        || is_allowed_webview_url("https://example.com")
        || is_allowed_webview_url("http://localhost:8080")
        || is_allowed_webview_url("ws://127.0.0.1")
        || is_allowed_webview_url("file:///C:/Windows/win.ini")
    {
        anyhow::bail!("is_allowed_webview_url failed origin policy");
    }
    let denied = resolve_virtual_request("https://example.com/payload.js", &registry);
    if denied.status != 403 || !denied.body.is_empty() {
        anyhow::bail!("WebView gateway did not deny external URL with 403 empty body");
    }
    let ui_resp = resolve_virtual_request(UI_ORIGIN, &registry);
    if ui_resp.status != 200 || ui_resp.body.is_empty() {
        anyhow::bail!("WebView gateway failed to serve UI_ORIGIN");
    }

    let webview_version = {
        #[cfg(windows)]
        {
            use windows::Win32::System::Com::{
                COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
            };
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            let need_uninit = hr.is_ok();
            let probe = crate::webview::probe_environment(&temp.0.join("wv2-smoke"));
            if need_uninit {
                unsafe { CoUninitialize() };
            }
            Some(probe?)
        }
        #[cfg(not(windows))]
        {
            None::<String>
        }
    };
    let webview_lockdown = serde_json::json!({
        "ok": true,
        "ui_status": ui_resp.status,
        "external_denied_status": denied.status,
        "runtime_version": webview_version,
    });

    // 7. Quick Switch mock check.
    let mut mock_core = HostCore::new(
        engine,
        catalog,
        WinSettings::default(),
        temp.0.join("settings.json"),
        Box::new(SmokeMockDialog::default()),
        false,
        "en-US".to_string(),
    );
    let show_effects = mock_core.prepare_for_show();
    if !show_effects.iter().any(|e| {
        matches!(
            e,
            HostEffect::SendToUi(HostToUi::StateUpdate {
                file_dialog_banner: Some(_),
                ..
            })
        )
    }) {
        anyhow::bail!("Quick Switch mock failed to detect active dialog banner");
    }
    let qs_effects = mock_core.handle_ui_message(UiToHost::QuickSwitchSelect {
        path: scan_root.display().to_string(),
        is_dir: true,
    });
    if !qs_effects
        .iter()
        .any(|e| matches!(e, HostEffect::HidePanel))
    {
        anyhow::bail!("Quick Switch select did not dismiss panel cleanly");
    }

    let explorer_folders = open_explorer_folders();
    #[cfg(windows)]
    let live_dialog_detected =
        crate::quick_switch::Win32DialogAdapter::probe_foreground_dialog().is_some();
    #[cfg(not(windows))]
    let live_dialog_detected = false;

    let smoke_root = temp.0.join("phase3-smoke");
    fs::create_dir_all(&smoke_root)?;
    let synthetic_cloud = smoke_root.join("synthetic-cloud.txt");
    fs::write(&synthetic_cloud, b"cloud-stub")?;
    let local_preview_file = smoke_root.join("local-note.txt");
    fs::write(&local_preview_file, b"Phase 3 smoke preview text\n")?;

    let ico_bytes = include_bytes!("../assets/lumen.ico");
    let ico_header_ok = ico_bytes.len() >= 6 && ico_bytes[0..4] == [0, 0, 1, 0];
    let embedded_icon_ok = {
        #[cfg(windows)]
        {
            if require_placeholder {
                crate::icons::verify_embedded_app_icon()
            } else {
                crate::icons::verify_embedded_app_icon() || ico_header_ok
            }
        }
        #[cfg(not(windows))]
        {
            let _ = require_placeholder;
            ico_header_ok
        }
    };
    if !embedded_icon_ok {
        anyhow::bail!("embedded Lumen icon verification failed");
    }

    let file_icons = FileIconCache::new();
    let pdf_icon = file_icons.icon_for_path(r"C:\NonExistent\CloudDoc.pdf", false, true);
    let dir_icon = file_icons.icon_for_path(r"C:\NonExistent\CloudDir", true, true);
    let file_icon_ok = if cfg!(windows) {
        pdf_icon
            .as_deref()
            .is_some_and(|u| u.starts_with("data:image/png;base64,"))
            && dir_icon
                .as_deref()
                .is_some_and(|u| u.starts_with("data:image/png;base64,"))
            && file_icons.cached_icon(".pdf").is_some()
            && file_icons.cached_icon("__dir__").is_some()
    } else {
        pdf_icon.is_none() && dir_icon.is_none()
    };
    if !file_icon_ok {
        anyhow::bail!("file icon cache check failed");
    }

    let onedrive_passive_zero_hydration = matches!(
        render_preview_with_synthetic_attrs(
            &synthetic_cloud,
            crate::preview::FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            None,
            None,
            &mut registry,
            0,
        ),
        PreviewOutcome::Placeholder { .. }
    );
    if let Some(sample) = onedrive_sample {
        let meta_before = fs::symlink_metadata(sample)?;
        let attrs_before = read_win_attributes(sample);
        let _ = file_icons.icon_for_path(&sample.display().to_string(), false, true);
        let meta_after = fs::symlink_metadata(sample)?;
        let attrs_after = read_win_attributes(sample);
        if meta_before.len() != meta_after.len()
            || meta_before.modified().ok() != meta_after.modified().ok()
            || attrs_before != attrs_after
        {
            anyhow::bail!(
                "OneDrive sample mutated during file icon lookup! attrs {:?}->{:?}",
                attrs_before,
                attrs_after
            );
        }
    }
    if !onedrive_passive_zero_hydration {
        anyhow::bail!("synthetic OneDrive placeholder must not hydrate passively");
    }

    let mut smoke_core = HostCore::new(
        EngineHandle::open(&smoke_root.join("smoke.sqlite"))?,
        AppCatalog::default(),
        WinSettings::default(),
        smoke_root.join("settings.json"),
        Box::new(NoopDialogAdapter),
        false,
        "en-US".to_string(),
    );
    let _ = smoke_core.handle_ui_message(UiToHost::SaveAiProvider {
        id: Some("openai-smoke".to_string()),
        name: "Smoke OpenAI".to_string(),
        base_url: "https://api.openai.com/v1".to_string(),
        model: "gpt-4o-mini".to_string(),
        api_format: Some("openai_chat".to_string()),
        api_key: Some("sk-smoke-secret".to_string()),
        clear_api_key: false,
        set_active: true,
    });
    let _ = smoke_core.handle_ui_message(UiToHost::SaveSnippet {
        id: None,
        title: "Smoke Snippet".to_string(),
        alias: "!sm".to_string(),
        content: "Today {{date}}".to_string(),
        pinned_to_home: true,
    });
    let _ = smoke_core.handle_ui_message(UiToHost::SetThemeMode {
        mode: "dark".to_string(),
    });
    let _ = smoke_core.handle_ui_message(UiToHost::SetClipboardConfig {
        enabled: true,
        limit: 50,
    });
    let snap_effects = smoke_core.handle_ui_message(UiToHost::RequestSettingsSnapshot);
    let snap = snap_effects
        .iter()
        .find_map(|eff| match eff {
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s)) => Some(s.as_ref()),
            _ => None,
        })
        .context("missing SettingsSnapshot effect")?;
    let persisted_settings_text =
        fs::read_to_string(smoke_root.join("settings.json")).unwrap_or_default();
    let settings_snapshot_ok = snap
        .ai_providers
        .iter()
        .any(|p| p.id == "openai-smoke" && p.has_api_key)
        && !persisted_settings_text.contains("sk-smoke-secret")
        && snap.theme_mode == "dark"
        && snap.snippets.iter().any(|s| s.alias == "!sm")
        && snap.clipboard_limit == 50;
    if !settings_snapshot_ok {
        anyhow::bail!("settings snapshot smoke verification failed");
    }

    let cancel_driver = Arc::new(AtomicBool::new(false));
    let cancel_for_driver = Arc::clone(&cancel_driver);
    let hyd_event = hydrate_with_driver(
        100,
        50,
        true,
        &cancel_driver,
        |_| {},
        |_offset, _len| {
            cancel_for_driver.store(true, Ordering::SeqCst);
            Ok(())
        },
        || Ok(true),
    );
    let saw_cancelled = matches!(hyd_event, HydrationEvent::Cancelled);

    let start_effs = smoke_core.begin_preview_hydration(
        "local-note.txt".to_string(),
        local_preview_file.display().to_string(),
        "OneDrive".to_string(),
        false,
    );
    let started_dl = start_effs.iter().any(|e| {
        matches!(
            e,
            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state: PreviewUiState::Downloading { .. }
            })
        )
    });
    let (hyd_gen, hyd_cancel) = start_effs
        .iter()
        .find_map(|e| match e {
            HostEffect::StartPreviewHydration {
                generation, cancel, ..
            } => Some((*generation, Arc::clone(cancel))),
            _ => None,
        })
        .context("missing StartPreviewHydration effect")?;

    let prog_effs = smoke_core.handle_preview_hydration_event(PreviewHydrationMsg {
        generation: hyd_gen,
        path: local_preview_file.display().to_string(),
        name: "local-note.txt".to_string(),
        provider: "OneDrive".to_string(),
        floating: false,
        event: HydrationEvent::Progress(Some(25)),
    });
    let progressed = prog_effs.iter().any(|e| {
        matches!(
            e,
            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state: PreviewUiState::Downloading {
                    progress: Some(25),
                    ..
                }
            })
        )
    });
    let cancel_effs = smoke_core.handle_ui_message(UiToHost::CancelPreviewHydration);
    let cancelled_state = hyd_cancel.load(Ordering::SeqCst)
        && cancel_effs.iter().any(|e| {
            matches!(
                e,
                HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                    state: PreviewUiState::Placeholder { .. }
                })
            )
        });
    let stale_ignored = smoke_core
        .handle_preview_hydration_event(PreviewHydrationMsg {
            generation: hyd_gen,
            path: local_preview_file.display().to_string(),
            name: "local-note.txt".to_string(),
            provider: "OneDrive".to_string(),
            floating: false,
            event: HydrationEvent::Completed,
        })
        .is_empty();
    let start_effs2 = smoke_core.begin_preview_hydration(
        "local-note.txt".to_string(),
        local_preview_file.display().to_string(),
        "OneDrive".to_string(),
        false,
    );
    let hyd_gen2 = start_effs2
        .iter()
        .find_map(|e| match e {
            HostEffect::StartPreviewHydration { generation, .. } => Some(*generation),
            _ => None,
        })
        .context("missing second StartPreviewHydration effect")?;
    let completed_effs = smoke_core.handle_preview_hydration_event(PreviewHydrationMsg {
        generation: hyd_gen2,
        path: local_preview_file.display().to_string(),
        name: "local-note.txt".to_string(),
        provider: "OneDrive".to_string(),
        floating: false,
        event: HydrationEvent::Completed,
    });
    let mut completed_ready = false;
    for eff in completed_effs {
        if let HostEffect::StartPreviewRender {
            generation,
            path,
            query,
            sheet_index,
            page,
            locale,
            floating,
            allow_cloud_download,
            ..
        } = eff
        {
            let outcome = {
                let reg_arc = smoke_core.preview_registry();
                let mut reg = reg_arc.lock().unwrap();
                crate::preview::render_preview_with_options(
                    Path::new(&path),
                    query.as_deref(),
                    &mut reg,
                    sheet_index,
                    page,
                    &locale,
                    Some(smoke_core.engine()),
                )
            };
            let rendered = smoke_core.handle_preview_render_completed(PreviewRenderResultMsg {
                generation,
                path,
                floating,
                allow_cloud_download,
                outcome,
            });
            completed_ready = rendered.iter().any(|e| {
                matches!(
                    e,
                    HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                        state: PreviewUiState::Ready { .. }
                    })
                )
            });
        }
    }
    let hydration_cancel_state_machine_ok = saw_cancelled
        && started_dl
        && progressed
        && cancelled_state
        && stale_ignored
        && completed_ready;
    if !hydration_cancel_state_machine_ok {
        anyhow::bail!("hydration cancel state machine smoke check failed");
    }

    struct PasswordSelectionMock;
    impl SelectionAdapter for PasswordSelectionMock {
        fn capture_foreground_context(&self, _target_hwnd: isize) -> Option<CapturedContext> {
            None
        }

        fn replace_foreground_selection(
            &self,
            _target_hwnd: isize,
            _replacement: &str,
        ) -> Result<bool> {
            Ok(false)
        }

        fn probe_foreground_context(&self, _target_hwnd: isize) -> SelectionProbe {
            SelectionProbe::PasswordBlocked
        }
    }
    let uia_password_blocked_ok = capture_context_with_fallback(
        &PasswordSelectionMock,
        0x1234,
        Some("fresh-clipboard-secret"),
        true,
    )
    .is_none();
    if !uia_password_blocked_ok {
        anyhow::bail!("password-blocked UIA context leaked fallback text");
    }

    let mut tracker = ClipboardTracker::new(10);
    let t0 = Instant::now();
    let base_none = tracker
        .fresh_text(true, t0, || Some("base".to_string()))
        .is_none();
    tracker.record_system_change(11, true, t0);
    let sensitive_none = tracker
        .fresh_text(true, t0, || Some("secret".to_string()))
        .is_none();
    tracker.record_system_change(12, false, t0);
    let normal_some =
        tracker.fresh_text(true, t0, || Some("hello".to_string())) == Some("hello".to_string());
    let expired_none = tracker
        .fresh_text(true, t0 + Duration::from_secs(61), || {
            Some("hello".to_string())
        })
        .is_none();
    let t1 = t0 + Duration::from_secs(1);
    tracker.record_system_change(13, false, t1);
    tracker.mark_consumed_or_stripped();
    let consumed_none = tracker
        .fresh_text(true, t1, || Some("hello2".to_string()))
        .is_none();
    tracker.mark_self_write(14);
    tracker.record_system_change(14, false, t1);
    let self_none = tracker
        .fresh_text(true, t1, || Some("self".to_string()))
        .is_none();
    let clipboard_freshness_and_sensitivity_ok =
        base_none && sensitive_none && normal_some && expired_none && consumed_none && self_none;
    if !clipboard_freshness_and_sensitivity_ok {
        anyhow::bail!("clipboard freshness and sensitivity smoke check failed");
    }

    let snips_dir = smoke_root.join("smoke-snips");
    let snips_path = snips_dir.join("snippets.json");
    let mut snip_lib = SnippetLibrary::load(&snips_path)?;
    snip_lib.upsert(None, "Smoke", "!s", "{{date}} {{clipboard}}", false)?;
    let expanded = crate::snippets::expand_template(
        "{{date}} {{clipboard}}",
        Some("{{date}} {{clipboard}}"),
        (2026, 12, 2, 9, 30),
    );
    let dacl_ok = {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file_mode = fs::metadata(&snips_path)?.permissions().mode() & 0o777;
            let dir_mode = fs::metadata(&snips_dir)?.permissions().mode() & 0o777;
            file_mode == 0o600 && dir_mode == 0o700
        }
        #[cfg(not(unix))]
        {
            snips_path.is_file()
        }
    };
    let snippets_dacl_and_non_recursive_ok =
        expanded == "2026-12-02 {{date}} {{clipboard}}" && dacl_ok;
    if !snippets_dacl_and_non_recursive_ok {
        anyhow::bail!("snippets DACL or non-recursive expansion check failed");
    }

    let ratio_ok = WindowSplitRatio::parse("21").is_some()
        && WindowSplitRatio::parse("70:30").is_some()
        && WindowSplitRatio::parse("121").is_some()
        && WindowSplitRatio::parse("95:5").is_none()
        && WindowSplitRatio::parse("1/2").is_none();
    let win_hits = parse_window_query("win 21", false);
    let hit_ok = win_hits
        .iter()
        .any(|h| h.command.id() == "window:auto-tile-2-1");
    let parsed_cmd_ok = matches!(
        parse_window_command_id("window:auto-tile-2-1"),
        Some(WindowCommand::AutoTileRatio(_))
    );
    let planner = WindowLayoutPlanner::with_gap(
        vec![DisplayWorkArea {
            monitor: RectPx::new(0, 0, 1920, 1080),
            work_area: RectPx::new(0, 0, 1920, 1080),
            is_primary: true,
        }],
        8,
    );
    let placement_ok = planner
        .placement(
            &WindowCommand::LeftHalf,
            &RectPx::new(100, 100, 800, 600),
            None,
        )
        .is_some();
    let _win_ctrl = WindowController::new();
    let window_ratio_and_uipi_ok = ratio_ok && hit_ok && parsed_cmd_ok && placement_ok;
    if !window_ratio_and_uipi_ok {
        anyhow::bail!("window ratio and UIPI planner check failed");
    }

    let fx_snap = crate::currency::CurrencyRateSnapshot::fallback();
    let fx_calc = crate::calc::evaluate_with_rates("$100 to cny", &fx_snap);
    let fx_offline_31_currencies_ok =
        fx_snap.rates.len() == 31 && fx_calc.as_ref().is_some_and(|c| c.copy_value == "724.00");
    if !fx_offline_31_currencies_ok {
        anyhow::bail!("offline 31-currency FX check failed");
    }

    let bm_file = smoke_root.join("Bookmarks");
    fs::write(
        &bm_file,
        r#"{"roots":{"bookmark_bar":{"children":[{"type":"url","name":"Rust Book","url":"https://doc.rust-lang.org/book/"}]}}}"#,
    )?;
    let mut bm_lib = BookmarkLibrary::with_sources(
        true,
        vec![crate::bookmarks::BookmarkSource {
            browser: "SmokeBrowser".to_string(),
            kind: crate::bookmarks::BookmarkSourceKind::ChromiumJson,
            path: bm_file.clone(),
        }],
    );
    bm_lib.refresh_if_needed();
    let first_bm_ok = bm_lib.parsed_file_count() == 1 && bm_lib.search("rust", 5).len() == 1;
    bm_lib.refresh_if_needed();
    let bookmarks_incremental_ok = first_bm_ok && bm_lib.parsed_file_count() == 1;
    if !bookmarks_incremental_ok {
        anyhow::bail!("bookmarks incremental refresh check failed");
    }

    let sse_listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let sse_addr = sse_listener.local_addr()?;
    let sse_thread = std::thread::spawn(move || -> anyhow::Result<()> {
        use std::io::{Read, Write};
        let (mut stream, _) = sse_listener.accept()?;
        let mut req_buf = [0u8; 2048];
        let _ = stream.read(&mut req_buf);
        let body = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"你好\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"世界\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        );
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(resp.as_bytes())?;
        stream.flush()?;
        Ok(())
    });
    let loopback_provider = TranslationProviderView {
        id: "loopback-smoke".to_string(),
        name: "Loopback".to_string(),
        base_url: format!("http://127.0.0.1:{}/v1", sse_addr.port()),
        model: "smoke-model".to_string(),
        api_format: "openai_chat".to_string(),
        has_api_key: false,
        active: true,
    };
    let ai_cancel = Arc::new(AtomicBool::new(false));
    let ai_state = stream_prompt(
        "translate",
        "Hello world",
        "simplified_chinese",
        &loopback_provider,
        None,
        &ai_cancel,
        |_| {},
    )?;
    let _ = sse_thread.join();
    let translation_loopback_sse_ok = ai_state.status == "done" && ai_state.output == "你好世界";
    if !translation_loopback_sse_ok {
        anyhow::bail!(
            "translation loopback SSE smoke check failed: status={} output={} err={:?}",
            ai_state.status,
            ai_state.output,
            ai_state.error
        );
    }

    let quick_switch = serde_json::json!({
        "ok": true,
        "mock_dialog_detected": true,
        "mock_switch_completed": true,
        "live_dialog_detected": live_dialog_detected,
        "explorer_folders_count": explorer_folders.len(),
    });

    // Phase 4 checks: OCR, WIC thumbnail, Gemma hardware probe, MFT fallback, Updater SHA-256.
    let ocr_languages = lumen::available_ocr_languages();
    let (ocr_roundtrip_ok, wic_thumbnail_ok) =
        verify_phase4_ocr_and_wic(&smoke_root, &ocr_languages)?;

    let hw = cached_hardware_capability();
    let mft_volumes = detect_ntfs_volumes();
    let mft_fallback_ok = verify_phase4_mft_fallback(&mft_volumes)?;
    let updater_sha256_ok = verify_phase4_updater_sha256(&smoke_root)?;

    let report = SmokeReport {
        ok: true,
        platform: if cfg!(windows) {
            "windows"
        } else {
            "non_windows"
        },
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        dpi_and_geometry,
        hotkey,
        app_catalog,
        engine_and_search,
        preview,
        webview_lockdown,
        quick_switch,
        embedded_icon_ok,
        file_icon_ok,
        settings_snapshot_ok,
        onedrive_passive_zero_hydration,
        hydration_cancel_state_machine_ok,
        uia_password_blocked_ok,
        clipboard_freshness_and_sensitivity_ok,
        snippets_dacl_and_non_recursive_ok,
        window_ratio_and_uipi_ok,
        fx_offline_31_currencies_ok,
        bookmarks_incremental_ok,
        translation_loopback_sse_ok,
        ocr_languages,
        ocr_roundtrip_ok,
        wic_thumbnail_ok,
        gemma_vulkan_available: hw.vulkan_available,
        gemma_gpu_name: hw.gpu_name.clone(),
        gemma_avx2_available: hw.avx2_available,
        gemma_backend: hw.recommended_backend.clone(),
        mft_ntfs_volumes: mft_volumes.len(),
        mft_fallback_ok,
        updater_sha256_ok,
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

fn read_win_attributes(path: &Path) -> Option<u32> {
    #[cfg(windows)]
    {
        use windows::Win32::Storage::FileSystem::{GetFileAttributesW, INVALID_FILE_ATTRIBUTES};
        use windows::core::HSTRING;
        let wide = HSTRING::from(path.as_os_str());
        let attrs = unsafe { GetFileAttributesW(&wide) };
        if attrs == INVALID_FILE_ATTRIBUTES {
            None
        } else {
            Some(attrs)
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

fn build_minimal_smoke_xlsx() -> Result<Vec<u8>> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut cursor);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, content) in [
            (
                "xl/workbook.xml",
                r#"<?xml version="1.0" encoding="UTF-8"?>
                   <workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
                             xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
                     <sheets>
                       <sheet name="Overview" sheetId="1" r:id="rId1"/>
                     </sheets>
                   </workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<?xml version="1.0" encoding="UTF-8"?>
                   <Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                     <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
                   </Relationships>"#,
            ),
            (
                "xl/worksheets/sheet1.xml",
                r#"<?xml version="1.0" encoding="UTF-8"?>
                   <worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
                     <sheetData>
                       <row r="1">
                         <c r="A1" t="inlineStr"><is><t>Revenue</t></is></c>
                         <c r="B1"><v>128</v></c>
                       </row>
                     </sheetData>
                   </worksheet>"#,
            ),
        ] {
            zip.start_file(name, options)?;
            zip.write_all(content.as_bytes())?;
        }
        zip.finish()?;
    }
    Ok(cursor.into_inner())
}

fn build_minimal_png(width: u32, height: u32) -> Vec<u8> {
    let mut rgb = vec![0u8; (width as usize) * (height as usize) * 3];
    for pixel in rgb.as_chunks_mut::<3>().0 {
        pixel[0] = 0x9A;
        pixel[1] = 0x62;
        pixel[2] = 0x20;
    }
    encode_rgb_png(width, height, &rgb)
}

fn encode_rgb_png(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &byte in data {
            crc ^= byte as u32;
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    }

    fn adler32(data: &[u8]) -> u32 {
        let mut a = 1u32;
        let mut b = 0u32;
        for &byte in data {
            a = (a + byte as u32) % 65521;
            b = (b + a) % 65521;
        }
        (b << 16) | a
    }

    fn push_chunk(out: &mut Vec<u8>, tag: &[u8; 4], payload: &[u8]) {
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        out.extend_from_slice(tag);
        out.extend_from_slice(payload);
        let mut crc_input = Vec::with_capacity(4 + payload.len());
        crc_input.extend_from_slice(tag);
        crc_input.extend_from_slice(payload);
        out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
    }

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB

    let row_rgb = (width as usize) * 3;
    let row_bytes = 1 + row_rgb;
    let mut raw = vec![0u8; row_bytes * (height as usize)];
    for y in 0..height as usize {
        let row_start = y * row_bytes;
        raw[row_start] = 0; // filter None
        let src_start = y * row_rgb;
        if src_start + row_rgb <= rgb.len() {
            raw[row_start + 1..row_start + row_bytes]
                .copy_from_slice(&rgb[src_start..src_start + row_rgb]);
        }
    }

    // Stored-block zlib stream supporting arbitrarily large uncompressed images.
    const MAX_STORED_BLOCK: usize = 65_535;
    let total_chunks = raw.len().div_ceil(MAX_STORED_BLOCK).max(1);
    let mut zlib = Vec::with_capacity(2 + total_chunks * 5 + raw.len() + 4);
    zlib.extend_from_slice(&[0x78, 0x01]);
    if raw.is_empty() {
        zlib.extend_from_slice(&[0x01, 0x00, 0x00, 0xFF, 0xFF]);
    } else {
        for (idx, chunk) in raw.chunks(MAX_STORED_BLOCK).enumerate() {
            let is_final = idx + 1 == total_chunks;
            zlib.push(if is_final { 0x01 } else { 0x00 });
            let len = chunk.len() as u16;
            let nlen = !len;
            zlib.extend_from_slice(&len.to_le_bytes());
            zlib.extend_from_slice(&nlen.to_le_bytes());
            zlib.extend_from_slice(chunk);
        }
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    push_chunk(&mut png, b"IHDR", &ihdr);
    push_chunk(&mut png, b"IDAT", &zlib);
    push_chunk(&mut png, b"IEND", &[]);
    png
}

fn verify_phase4_ocr_and_wic(smoke_root: &Path, ocr_languages: &[String]) -> Result<(bool, bool)> {
    #[cfg(windows)]
    {
        let ocr_png = render_smoke_ocr_banner_png(320, 96, "Lumen 2026 测试")?;
        let wic_ok = verify_wic_png_decode_and_scale(&ocr_png, 320, 96);
        if !wic_ok {
            anyhow::bail!("WIC PNG decode and IWICBitmapScaler smoke check failed");
        }

        let ocr_ok = if ocr_languages.is_empty() {
            lumen::ocr_image_bytes(&ocr_png).is_err()
        } else {
            let text = lumen::ocr_image_bytes(&ocr_png)
                .context("WinRT ocr_image_bytes failed on synthetic GDI banner")?;
            if !text.to_ascii_lowercase().contains("lumen") {
                anyhow::bail!("WinRT OCR did not recognize 'Lumen' in banner: {text:?}");
            }
            let ocr_dir = smoke_root.join("ocr-smoke");
            fs::create_dir_all(&ocr_dir)?;
            let banner_path = ocr_dir.join("ocr-banner.png");
            fs::write(&banner_path, &ocr_png)?;
            let ocr_db = smoke_root.join("ocr-smoke.sqlite");
            let scope = lumen::Scope {
                roots: vec![ocr_dir.clone()],
                ..lumen::Scope::default()
            };
            lumen::scan(&ocr_db, &scope)?;
            lumen::apply_content_scope_with_image_ocr(&ocr_db, vec![ocr_dir], false, true)?;
            lumen::index_content(&ocr_db, 16)?;
            let mut session = lumen::SearchSession::open(&ocr_db)?;
            let hits = session.search("Lumen", lumen::Mode::Text, 10)?;
            if !hits.iter().any(|h| h.name == "ocr-banner.png") {
                anyhow::bail!("OCR-indexed banner missing from FTS5 search hits: {hits:?}");
            }
            true
        };
        Ok((ocr_ok, wic_ok))
    }

    #[cfg(not(windows))]
    {
        let _ = (smoke_root, ocr_languages);
        let white = vec![0xFFu8; 64 * 32 * 3];
        let png = encode_rgb_png(64, 32, &white);
        let wic_ok = png.starts_with(b"\x89PNG\r\n\x1a\n");
        let ocr_ok = lumen::ocr_image_bytes(&png).is_err();
        if !wic_ok || !ocr_ok {
            anyhow::bail!("non-Windows Phase 4 PNG/OCR fallback smoke check failed");
        }
        Ok((ocr_ok, wic_ok))
    }
}

#[cfg(windows)]
fn render_smoke_ocr_banner_png(width: u32, height: u32, text: &str) -> Result<Vec<u8>> {
    use std::mem::size_of;
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::Graphics::Gdi::{
        ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS,
        CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, GdiFlush, HBITMAP, HDC, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS,
        SelectObject, SetBkMode, SetTextColor, TRANSPARENT, TextOutW,
    };
    use windows::core::w;

    struct DcGuard(HDC);
    impl Drop for DcGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = DeleteDC(self.0);
                }
            }
        }
    }

    struct SelectedGuard {
        hdc: HDC,
        prev: HGDIOBJ,
        owned: HGDIOBJ,
    }
    impl Drop for SelectedGuard {
        fn drop(&mut self) {
            unsafe {
                if !self.prev.is_invalid() {
                    let _ = SelectObject(self.hdc, self.prev);
                }
                if !self.owned.is_invalid() {
                    let _ = DeleteObject(self.owned);
                }
            }
        }
    }

    let hdc = DcGuard(unsafe { CreateCompatibleDC(None) });
    anyhow::ensure!(!hdc.0.is_invalid(), "CreateCompatibleDC failed");

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bits_ptr: *mut core::ffi::c_void = core::ptr::null_mut();
    let hbm: HBITMAP = unsafe {
        CreateDIBSection(Some(hdc.0), &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0)
            .context("CreateDIBSection failed")?
    };
    let prev_bm = unsafe { SelectObject(hdc.0, HGDIOBJ::from(hbm)) };
    let _bm_guard = SelectedGuard {
        hdc: hdc.0,
        prev: prev_bm,
        owned: HGDIOBJ::from(hbm),
    };
    anyhow::ensure!(!bits_ptr.is_null(), "CreateDIBSection returned null buffer");

    let pixel_count = (width as usize) * (height as usize);
    let bgra_len = pixel_count * 4;
    let bgra = unsafe { std::slice::from_raw_parts_mut(bits_ptr.cast::<u8>(), bgra_len) };
    bgra.fill(0xFF);

    let font: HFONT = unsafe {
        CreateFontW(
            40,
            0,
            0,
            0,
            700,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            0,
            w!("Segoe UI"),
        )
    };
    let prev_font = if !font.is_invalid() {
        unsafe { SelectObject(hdc.0, HGDIOBJ::from(font)) }
    } else {
        HGDIOBJ::default()
    };
    let _font_guard = SelectedGuard {
        hdc: hdc.0,
        prev: prev_font,
        owned: HGDIOBJ::from(font),
    };

    unsafe {
        let _ = SetBkMode(hdc.0, TRANSPARENT);
        let _ = SetTextColor(hdc.0, COLORREF(0x0000_0000));
        let wide: Vec<u16> = text.encode_utf16().collect();
        let _ = TextOutW(hdc.0, 20, 26, &wide);
        let _ = GdiFlush();
    }

    let mut rgb = Vec::with_capacity(pixel_count * 3);
    let (chunks, _) = bgra.as_chunks::<4>();
    for px in chunks {
        rgb.push(px[2]); // R
        rgb.push(px[1]); // G
        rgb.push(px[0]); // B
    }
    Ok(encode_rgb_png(width, height, &rgb))
}

#[cfg(windows)]
fn verify_wic_png_decode_and_scale(png_bytes: &[u8], expected_w: u32, expected_h: u32) -> bool {
    use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK};
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, IWICImagingFactory, WICBitmapInterpolationModeFant,
        WICDecodeMetadataCacheOnDemand,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows::Win32::UI::Shell::SHCreateMemStream;

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let _com = if hr == S_OK || hr == S_FALSE {
        ComGuard(true)
    } else if hr == RPC_E_CHANGED_MODE {
        ComGuard(false)
    } else {
        return false;
    };

    let Ok(factory) = (unsafe {
        CoCreateInstance::<_, IWICImagingFactory>(
            &CLSID_WICImagingFactory,
            None,
            CLSCTX_INPROC_SERVER,
        )
    }) else {
        return false;
    };
    let Some(stream) = (unsafe { SHCreateMemStream(Some(png_bytes)) }) else {
        return false;
    };
    let Ok(decoder) = (unsafe {
        factory.CreateDecoderFromStream(&stream, core::ptr::null(), WICDecodeMetadataCacheOnDemand)
    }) else {
        return false;
    };
    let Ok(frame) = (unsafe { decoder.GetFrame(0) }) else {
        return false;
    };
    let (mut w, mut h) = (0u32, 0u32);
    if unsafe { frame.GetSize(&mut w, &mut h) }.is_err() || w != expected_w || h != expected_h {
        return false;
    }
    let Ok(scaler) = (unsafe { factory.CreateBitmapScaler() }) else {
        return false;
    };
    if unsafe { scaler.Initialize(&frame, 80, 24, WICBitmapInterpolationModeFant) }.is_err() {
        return false;
    }
    let (mut sw, mut sh) = (0u32, 0u32);
    unsafe { scaler.GetSize(&mut sw, &mut sh) }.is_ok() && sw == 80 && sh == 24
}

fn verify_phase4_mft_fallback(mft_volumes: &[NtfsVolumeInfo]) -> Result<bool> {
    if parse_usn_enum_buffer(&[]).is_ok() {
        anyhow::bail!("parse_usn_enum_buffer unexpectedly accepted empty buffer");
    }

    // Construct a minimal valid USN_RECORD_V2 enum page (`next_frn = 42`, file = "test.txt").
    let name_utf16: Vec<u16> = "test.txt".encode_utf16().collect();
    let name_bytes_len = name_utf16.len() * 2;
    let rec_len = (60 + name_bytes_len).div_ceil(8) * 8;
    let mut page = vec![0u8; 8 + rec_len];
    page[..8].copy_from_slice(&42u64.to_le_bytes());
    let rec = &mut page[8..];
    rec[0..4].copy_from_slice(&(rec_len as u32).to_le_bytes());
    rec[4..6].copy_from_slice(&2u16.to_le_bytes()); // MajorVersion = 2
    rec[6..8].copy_from_slice(&0u16.to_le_bytes()); // MinorVersion = 0
    rec[8..16].copy_from_slice(&100u64.to_le_bytes()); // FileReferenceNumber
    rec[16..24].copy_from_slice(&5u64.to_le_bytes()); // ParentFileReferenceNumber
    rec[52..56].copy_from_slice(&crate::mft::FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.to_le_bytes());
    rec[56..58].copy_from_slice(&(name_bytes_len as u16).to_le_bytes());
    rec[58..60].copy_from_slice(&60u16.to_le_bytes());
    for (idx, code_unit) in name_utf16.iter().enumerate() {
        rec[60 + idx * 2..62 + idx * 2].copy_from_slice(&code_unit.to_le_bytes());
    }

    let parsed = parse_usn_enum_buffer(&page)?;
    if parsed.next_file_reference_number != 42
        || parsed.records.len() != 1
        || parsed.records[0].file_name != "test.txt"
        || !parsed.records[0].flags.is_cloud_placeholder
    {
        anyhow::bail!("USN enum buffer smoke check failed");
    }

    let invalid_fallback = matches!(
        enumerate_ntfs_mft("invalid", &AtomicBool::new(false)),
        MftScanOutcome::FallbackToStandard { .. }
    );
    let cancelled_ok = matches!(
        enumerate_ntfs_mft(r"C:\", &AtomicBool::new(true)),
        MftScanOutcome::Cancelled
    );
    let unused_drive_fallback = (b'D'..=b'Z')
        .map(|b| b as char)
        .find(|ch| {
            let letter = format!("{ch}:");
            !mft_volumes
                .iter()
                .any(|v| v.drive_letter.eq_ignore_ascii_case(&letter))
        })
        .is_none_or(|ch| {
            matches!(
                enumerate_ntfs_mft(&format!("{ch}:\\"), &AtomicBool::new(false)),
                MftScanOutcome::FallbackToStandard { .. }
            )
        });

    let ok = invalid_fallback && cancelled_ok && unused_drive_fallback;
    if !ok {
        anyhow::bail!("MFT fallback smoke check failed");
    }
    Ok(ok)
}

fn verify_phase4_updater_sha256(smoke_root: &Path) -> Result<bool> {
    let payload = b"lumen-smoke-installer-payload-v1";
    let mut hasher = Sha256::new();
    hasher.update(payload);
    let expected_hex = hasher.finalize_hex();

    let installer_path = smoke_root.join("Lumen-Setup-Smoke.exe");
    fs::write(&installer_path, payload)?;

    let pass_ok = verify_file_sha256(&installer_path, &expected_hex).is_ok();
    let tamper_rejected = verify_file_sha256(&installer_path, &"0".repeat(64)).is_err();
    let semver_ok = is_newer_version("1.1.0", env!("CARGO_PKG_VERSION"))
        && !is_newer_version(env!("CARGO_PKG_VERSION"), env!("CARGO_PKG_VERSION"));

    let valid_manifest_json = serde_json::json!({
        "version": "1.1.0",
        "build": "1001",
        "url": "https://github.com/Surfire/Lumen/releases/download/v1.1.0/Lumen-Setup-1.1.0.exe",
        "sha256": expected_hex,
        "size": payload.len() as u64,
        "notes": "Smoke test release"
    });
    let valid_ok =
        parse_release_manifest(valid_manifest_json.to_string().as_bytes(), false).is_ok();
    let http_rejected_json = serde_json::json!({
        "version": "1.1.0",
        "build": "1001",
        "url": "http://example.com/Lumen-Setup-1.1.0.exe",
        "sha256": expected_hex,
        "size": payload.len() as u64,
        "notes": "Insecure"
    });
    let http_rejected =
        parse_release_manifest(http_rejected_json.to_string().as_bytes(), false).is_err();

    let ok = pass_ok && tamper_rejected && semver_ok && valid_ok && http_rejected;
    if !ok {
        anyhow::bail!("updater SHA-256 smoke check failed");
    }
    Ok(ok)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::DefaultFileAction;

    fn make_host_core(temp: &Path) -> HostCore {
        let db = temp.join("test.sqlite");
        let engine = EngineHandle::open(&db).unwrap();
        let mut settings = WinSettings::default();
        settings.quick_switch_folders.push(QuickSwitchFolder {
            path: temp.display().to_string(),
            name: "TempRoot".to_string(),
            pinned: true,
        });
        HostCore::new(
            engine,
            AppCatalog::default(),
            settings,
            temp.join("settings.json"),
            Box::new(SmokeMockDialog::default()),
            true,
            "zh-CN".to_string(),
        )
    }

    #[test]
    fn compute_panel_window_rect_scales_and_clamps_to_work_area() {
        let rect = compute_panel_window_rect((100, 40, 2020, 1120), (680, 400), 144);
        // 680 * 1.5 = 1020; 400 * 1.5 = 600
        assert_eq!(rect.2, 1020);
        assert_eq!(rect.3, 600);
        assert_eq!(rect.0, 100 + (1920 - 1020) / 2);
        assert!(rect.1 >= 40 && rect.1 + rect.3 <= 1120);
    }

    #[test]
    fn host_core_handles_all_ui_to_host_transitions() {
        let temp = create_smoke_temp_dir().unwrap();
        let mut core = make_host_core(&temp.0);

        let show_effects = core.prepare_for_show();
        assert!(show_effects.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::StateUpdate {
                panel_mode,
                file_dialog_banner: Some(_),
                results,
                ..
            }) if panel_mode == "quick_switch" && !results.is_empty()
        )));

        let moved = core.handle_ui_message(UiToHost::MoveSelection { delta: 1 });
        assert!(
            moved
                .iter()
                .any(|e| matches!(e, HostEffect::PushSelectionUpdate(0)))
        );
        assert!(
            !moved
                .iter()
                .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::StateUpdate { .. })))
        );

        let inline = core.handle_ui_message(UiToHost::ToggleInlinePreview);
        assert!(inline.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { .. })
        )));
        let sheet = core.handle_ui_message(UiToHost::PreviewSheetSelect { index: 1 });
        assert!(sheet.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { .. })
        )));
        let close_inline = core.handle_ui_message(UiToHost::ToggleInlinePreview);
        assert!(close_inline.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state: PreviewUiState::Hidden
            })
        )));

        let _ = core.handle_ui_message(UiToHost::OpenFloatingPreview);
        let close_float = core.handle_ui_message(UiToHost::CloseFloatingPreview);
        assert!(
            close_float
                .iter()
                .any(|e| matches!(e, HostEffect::HideFloatingPreview))
        );

        let ctx = core.handle_ui_message(UiToHost::RunContextAction {
            action_id: "scope_into".to_string(),
            path: temp.0.display().to_string(),
        });
        assert!(ctx.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::StateUpdate { scope_stack, .. }) if scope_stack.len() == 1
        )));

        let _ = core.handle_ui_message(UiToHost::ToggleContextMenu);
        let query = core.handle_ui_message(UiToHost::QueryChanged {
            query: "budget".to_string(),
            scope_stack: Vec::new(),
            mode: Some("name".to_string()),
        });
        assert!(query.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::StateUpdate { query, .. }) if query == "budget"
        )));

        let ready = core.handle_ui_message(UiToHost::Ready);
        assert!(ready.iter().any(|e| matches!(e, HostEffect::ResizePanel)));

        let push = core.handle_ui_message(UiToHost::PushFolderScope {
            path: temp.0.display().to_string(),
            name: "Smoke".to_string(),
        });
        assert!(push.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::StateUpdate { scope_stack, .. }) if scope_stack.len() == 1
        )));

        let pop = core.handle_ui_message(UiToHost::PopFolderScope);
        assert!(pop.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::StateUpdate { scope_stack, .. }) if scope_stack.is_empty()
        )));

        core.handle_ui_message(UiToHost::ImeComposition { active: true });
        assert!(core.ime_composing());
        core.handle_ui_message(UiToHost::ImeComposition { active: false });
        assert!(!core.ime_composing());

        let alias_effects = core.handle_ui_message(UiToHost::SetFolderAlias {
            alias: "docs".to_string(),
            path: temp.0.display().to_string(),
        });
        assert!(alias_effects.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast {
                is_error: false,
                ..
            })
        )));
        assert!(core.settings.folder_aliases.contains_key("docs"));

        core.handle_ui_message(UiToHost::RemoveFolderAlias {
            alias: "docs".to_string(),
        });
        assert!(!core.settings.folder_aliases.contains_key("docs"));

        let hotkey_effects = core.handle_ui_message(UiToHost::SetHotKey {
            modifiers: 0x0006,
            vk: 0x20,
        });
        assert!(hotkey_effects.iter().any(|e| matches!(
            e,
            HostEffect::RebindHotKey(cfg) if cfg.modifiers == 0x0006 && cfg.vk == 0x20
        )));

        let action_effects = core.handle_ui_message(UiToHost::SetDefaultFileAction {
            action: DefaultFileAction::Reveal,
        });
        assert!(action_effects.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::StateUpdate {
                default_file_action: DefaultFileAction::Reveal,
                ..
            })
        )));

        let _ = core.handle_ui_message(UiToHost::QueryChanged {
            query: String::new(),
            scope_stack: Vec::new(),
            mode: None,
        });
        let activate_qs = core.handle_ui_message(UiToHost::Activate {
            index: 0,
            alternate: false,
        });
        assert!(
            activate_qs
                .iter()
                .any(|e| matches!(e, HostEffect::HidePanel))
        );

        let _ = core.prepare_for_show();
        let qs_select = core.handle_ui_message(UiToHost::QuickSwitchSelect {
            path: temp.0.display().to_string(),
            is_dir: true,
        });
        assert!(qs_select.iter().any(|e| matches!(e, HostEffect::HidePanel)));

        let _ = core.prepare_for_show();
        let dismiss_qs = core.handle_ui_message(UiToHost::QuickSwitchDismiss);
        assert!(dismiss_qs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::StateUpdate {
                file_dialog_banner: None,
                ..
            })
        )));

        let close = core.handle_ui_message(UiToHost::ClosePanel);
        assert!(close.iter().any(|e| matches!(e, HostEffect::HidePanel)));
    }

    #[test]
    fn smoke_handles_onedrive_sample_without_mutation() {
        let temp = create_smoke_temp_dir().unwrap();
        let sample = temp.0.join("cloud-placeholder.txt");
        fs::write(&sample, b"placeholder-stub-bytes").unwrap();
        run_smoke_with(Some(&sample), false).expect("smoke with sample path succeeds");
    }

    #[test]
    fn merge_quick_switch_folders_dedupes_case_insensitively() {
        let pinned = vec![
            QuickSwitchFolder {
                path: r"C:\Users\Alice\Docs\".to_string(),
                name: "Docs".to_string(),
                pinned: true,
            },
            QuickSwitchFolder {
                path: r"C:\".to_string(),
                name: "C:".to_string(),
                pinned: true,
            },
        ];
        let explorer = vec![
            QuickSwitchFolder {
                path: r"c:\users\alice\docs".to_string(),
                name: "docs".to_string(),
                pinned: false,
            },
            QuickSwitchFolder {
                path: r"c:\".to_string(),
                name: "C:".to_string(),
                pinned: false,
            },
            QuickSwitchFolder {
                path: r"C:\Users\Alice\Downloads".to_string(),
                name: "Downloads".to_string(),
                pinned: false,
            },
        ];
        let merged = merge_quick_switch_folders(&pinned, explorer);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].name, "Docs");
        assert!(merged[0].pinned);
        assert_eq!(merged[1].path, r"C:\");
        assert_eq!(merged[2].name, "Downloads");
        assert!(!merged[2].pinned);
    }

    #[test]
    fn phase3_host_core_settings_theme_locale_and_ai_secrets() {
        let temp = create_smoke_temp_dir().unwrap();
        let mut core = make_host_core(&temp.0);

        let open_eff = core.handle_ui_message(UiToHost::OpenSettings {
            tab: Some("ai".to_string()),
        });
        assert!(open_eff.iter().any(|e| matches!(e, HostEffect::HidePanel)));
        assert!(open_eff.iter().any(|e| matches!(
            e,
            HostEffect::OpenSettingsWindow(Some(t)) if t == "ai"
        )));

        let dark_eff = core.handle_ui_message(UiToHost::SetThemeMode {
            mode: "dark".to_string(),
        });
        assert!(
            dark_eff
                .iter()
                .any(|e| matches!(e, HostEffect::UpdateTheme(true)))
        );
        let light_eff = core.handle_ui_message(UiToHost::SetThemeMode {
            mode: "light".to_string(),
        });
        assert!(
            light_eff
                .iter()
                .any(|e| matches!(e, HostEffect::UpdateTheme(false)))
        );
        let sys_eff = core.handle_ui_message(UiToHost::SetThemeMode {
            mode: "system".to_string(),
        });
        assert!(
            sys_eff
                .iter()
                .any(|e| matches!(e, HostEffect::UpdateTheme(true)))
        );

        let zh_eff = core.handle_ui_message(UiToHost::SetLocale {
            locale: Some("en-US".to_string()),
        });
        assert!(zh_eff.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::StateUpdate { locale, .. }) if locale == "en-US"
        )));
        assert!(
            zh_eff
                .iter()
                .any(|e| matches!(e, HostEffect::UpdateLocale(false)))
        );
        assert_eq!(settings_window_title(false), "Lumen Settings");
        let auto_eff = core.handle_ui_message(UiToHost::SetLocale { locale: None });
        assert!(auto_eff.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::StateUpdate { locale, .. }) if locale == "zh-CN"
        )));
        assert!(
            auto_eff
                .iter()
                .any(|e| matches!(e, HostEffect::UpdateLocale(true)))
        );
        assert_eq!(settings_window_title(true), "Lumen 偏好设置");

        let save_ai_eff = core.handle_ui_message(UiToHost::SaveAiProvider {
            id: Some("p-test".to_string()),
            name: "Test Provider".to_string(),
            base_url: "https://api.example.com/v1".to_string(),
            model: "gpt-test".to_string(),
            api_format: Some("anthropic_messages".to_string()),
            api_key: Some("sk-secret-key-999".to_string()),
            clear_api_key: false,
            set_active: true,
        });
        assert!(save_ai_eff.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                if s.ai_providers.iter().any(|p| p.id == "p-test" && p.has_api_key && p.api_format == "anthropic_messages")
        )));
        let raw_settings = fs::read_to_string(temp.0.join("settings.json")).unwrap();
        assert!(!raw_settings.contains("sk-secret-key-999"));

        let del_ai_eff = core.handle_ui_message(UiToHost::DeleteAiProvider {
            id: "p-test".to_string(),
        });
        assert!(del_ai_eff.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                if !s.ai_providers.iter().any(|p| p.id == "p-test")
        )));
    }

    #[test]
    fn phase3_host_core_clipboard_and_snippets_lifecycle() {
        let temp = create_smoke_temp_dir().unwrap();
        let mut core = make_host_core(&temp.0);

        let cfg_eff = core.handle_ui_message(UiToHost::SetClipboardConfig {
            enabled: true,
            limit: 25,
        });
        assert!(cfg_eff.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s)) if s.clipboard_limit == 25
        )));

        core.record_system_clipboard_change(
            101,
            false,
            Some("alpha item".to_string()),
            Some("Notepad".to_string()),
        );
        core.record_system_clipboard_change(
            102,
            false,
            Some("beta item".to_string()),
            Some("Terminal".to_string()),
        );
        let cb_ids: Vec<String> = core
            .clipboard
            .search("", 10)
            .into_iter()
            .map(|c| c.id)
            .collect();
        assert_eq!(cb_ids.len(), 2);
        let first_id = cb_ids[0].clone();
        let second_id = cb_ids[1].clone();

        let _ = core.handle_ui_message(UiToHost::ClipboardAction {
            id: Some(first_id.clone()),
            action: "pin".to_string(),
        });
        assert!(
            core.clipboard
                .search("", 10)
                .into_iter()
                .find(|c| c.id == first_id)
                .is_some_and(|c| c.pinned)
        );

        let _ = core.handle_ui_message(UiToHost::ClipboardAction {
            id: Some(first_id.clone()),
            action: "toggle_pin".to_string(),
        });
        assert!(
            core.clipboard
                .search("", 10)
                .into_iter()
                .find(|c| c.id == first_id)
                .is_some_and(|c| !c.pinned)
        );

        let _ = core.handle_ui_message(UiToHost::ClipboardAction {
            id: Some(first_id.clone()),
            action: "pin".to_string(),
        });
        let _ = core.handle_ui_message(UiToHost::ClipboardAction {
            id: Some(second_id.clone()),
            action: "unpin".to_string(),
        });
        let copy_eff = core.handle_ui_message(UiToHost::ClipboardAction {
            id: Some(first_id.clone()),
            action: "copy".to_string(),
        });
        assert!(
            copy_eff
                .iter()
                .any(|e| matches!(e, HostEffect::CopyText { .. }))
        );
        let paste_eff = core.handle_ui_message(UiToHost::ClipboardAction {
            id: Some(first_id.clone()),
            action: "paste".to_string(),
        });
        assert!(
            paste_eff
                .iter()
                .any(|e| matches!(e, HostEffect::PasteText { .. }))
        );

        let _ = core.handle_ui_message(UiToHost::ClipboardAction {
            id: None,
            action: "clear_unpinned".to_string(),
        });
        assert_eq!(core.clipboard.search("", 10).len(), 1);

        let _ = core.handle_ui_message(UiToHost::ClipboardAction {
            id: Some(first_id.clone()),
            action: "delete".to_string(),
        });
        assert!(core.clipboard.search("", 10).is_empty());

        core.record_system_clipboard_change(103, false, Some("gamma item".to_string()), None);
        let _ = core.handle_ui_message(UiToHost::ClipboardAction {
            id: None,
            action: "clear_all".to_string(),
        });
        assert!(core.clipboard.search("", 10).is_empty());

        let save_snip = core.handle_ui_message(UiToHost::SaveSnippet {
            id: None,
            title: "Greet".to_string(),
            alias: "!hi".to_string(),
            content: "Hello {{clipboard}}".to_string(),
            pinned_to_home: false,
        });
        let snip_id = save_snip
            .iter()
            .find_map(|e| match e {
                HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s)) => {
                    s.snippets.first().map(|sn| sn.id.clone())
                }
                _ => None,
            })
            .unwrap();
        let _ = core.handle_ui_message(UiToHost::ToggleSnippetPin {
            id: snip_id.clone(),
        });
        assert!(
            core.snippets
                .all_views()
                .into_iter()
                .find(|s| s.id == snip_id)
                .is_some_and(|s| s.pinned_to_home)
        );
        let act_eff = core.handle_ui_message(UiToHost::RunContextAction {
            action_id: "activate_snippet".to_string(),
            path: snip_id.clone(),
        });
        assert!(
            act_eff
                .iter()
                .any(|e| matches!(e, HostEffect::PasteText { .. }))
        );
        let _ = core.handle_ui_message(UiToHost::DeleteSnippet {
            id: snip_id.clone(),
        });
        assert!(core.snippets.all_views().is_empty());
    }

    #[test]
    fn phase3_host_core_hydration_ai_scripts_and_window_commands() {
        let temp = create_smoke_temp_dir().unwrap();
        let mut core = make_host_core(&temp.0);

        let cloud_stub = temp.0.join("cloud-doc.txt");
        fs::write(&cloud_stub, b"preview body").unwrap();
        let hyd_eff = core.begin_preview_hydration(
            "cloud-doc.txt".to_string(),
            cloud_stub.display().to_string(),
            "OneDrive".to_string(),
            true,
        );
        assert!(
            hyd_eff
                .iter()
                .any(|e| matches!(e, HostEffect::StartPreviewHydration { floating: true, .. }))
        );
        let cancel_eff = core.handle_ui_message(UiToHost::CancelPreviewHydration);
        assert!(cancel_eff.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state: PreviewUiState::Placeholder { .. }
            })
        )));

        core.handle_ui_message(UiToHost::QueryChanged {
            query: "win ".to_string(),
            scope_stack: Vec::new(),
            mode: None,
        });
        let move_eff = core.handle_ui_message(UiToHost::MoveSelection { delta: 1 });
        assert!(
            !move_eff
                .iter()
                .any(|e| matches!(e, HostEffect::StartPreviewHydration { .. }))
        );

        let ai_req = core.handle_ui_message(UiToHost::RunAiPrompt {
            mode: "translate".to_string(),
            text: "Hello".to_string(),
            target_lang: Some("japanese".to_string()),
        });
        assert!(ai_req.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::AiStreamUpdate(_)) | HostEffect::StartAiPrompt { .. }
        )));
        let ai_cancel = core.handle_ui_message(UiToHost::CancelAiPrompt);
        assert!(
            ai_cancel
                .iter()
                .any(|e| matches!(e, HostEffect::ResizePanel))
        );

        let script_dir = temp.0.join("scripts");
        fs::create_dir_all(&script_dir).unwrap();
        let script_file = script_dir.join("hello.bat");
        fs::write(
            &script_file,
            "@echo off\r\nrem @lumen.title Hello Batch\r\necho hi-script\r\n",
        )
        .unwrap();
        let sc_cfg = core.handle_ui_message(UiToHost::SetScriptsConfig {
            enabled: true,
            folder: Some(script_dir.display().to_string()),
        });
        assert!(sc_cfg.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s)) if !s.scripts.is_empty()
        )));
        let refresh_eff = core.handle_ui_message(UiToHost::RefreshScripts);
        let script_id = refresh_eff
            .iter()
            .find_map(|e| match e {
                HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s)) => {
                    s.scripts.first().map(|sc| sc.id.clone())
                }
                _ => None,
            })
            .unwrap();
        let run_sc = core.handle_ui_message(UiToHost::RunContextAction {
            action_id: script_id.clone(),
            path: script_id.clone(),
        });
        assert!(run_sc.iter().any(|e| matches!(
            e,
            HostEffect::RunScript { entry, .. } if entry.id == script_id
        )));

        let win_eff = core.handle_ui_message(UiToHost::RunContextAction {
            action_id: "window:left-half".to_string(),
            path: "window:left-half".to_string(),
        });
        assert!(win_eff.iter().any(|e| matches!(
            e,
            HostEffect::ExecuteWindowCommand { cmd_id, .. } if cmd_id == "window:left-half"
        )));

        let all_cmds = [
            "window:left-half",
            "window:right-half",
            "window:top-half",
            "window:bottom-half",
            "window:top-third",
            "window:middle-third",
            "window:bottom-third",
            "window:top-two-thirds",
            "window:bottom-two-thirds",
            "window:maximize",
            "window:center",
            "window:almost-maximize",
            "window:next-display",
            "window:previous-display",
            "window:restore",
            "window:auto-tile",
            "window:auto-tile-2-1",
            "window:auto-tile-1-2-1",
        ];
        for id in all_cmds {
            let parsed = parse_window_command_id(id)
                .unwrap_or_else(|| panic!("expected parse_window_command_id({id}) to succeed"));
            assert_eq!(parsed.id(), id);
        }
    }

    #[test]
    fn phase4_host_core_gemma_mft_ocr_and_updater_transitions() {
        let temp = create_smoke_temp_dir().unwrap();
        let mut core = make_host_core(&temp.0);

        // Snapshot defaults on Phase 4 fields.
        let snap_eff = core.handle_ui_message(UiToHost::RequestSettingsSnapshot);
        let initial_snap = snap_eff
            .iter()
            .find_map(|e| match e {
                HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s)) => Some(s.as_ref()),
                _ => None,
            })
            .unwrap();
        assert_eq!(initial_snap.app_version, env!("CARGO_PKG_VERSION"));
        assert!(initial_snap.mft_acceleration_enabled);
        assert!(!initial_snap.gemma_semantic_enabled);
        assert!(initial_snap.auto_check_updates);
        assert_eq!(initial_snap.update_status.state, "idle");
        assert!(!initial_snap.gemma_status.recommended_backend.is_empty());

        // MFT + Gemma semantic toggles persist and reflect in snapshots.
        let mft_eff = core.handle_ui_message(UiToHost::SetMftAcceleration { enabled: true });
        assert!(mft_eff.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                if s.mft_acceleration_enabled && s.mft_status.enabled
        )));
        let sem_eff = core.handle_ui_message(UiToHost::SetGemmaSemanticEnabled { enabled: true });
        assert!(sem_eff.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s)) if s.gemma_semantic_enabled
        )));

        // RefreshGemmaStatus & OpenGemmaDir
        let refresh_eff = core.handle_ui_message(UiToHost::RefreshGemmaStatus);
        assert!(
            refresh_eff
                .iter()
                .any(|e| matches!(e, HostEffect::SendToSettings(HostToUi::SettingsSnapshot(_))))
        );
        let open_dir_eff = core.handle_ui_message(UiToHost::OpenGemmaDir);
        assert!(
            open_dir_eff
                .iter()
                .any(|e| matches!(e, HostEffect::OpenGemmaDir(_)))
        );

        // Gemma download start -> progress -> cancel -> finish state transitions.
        let dl_eff = core.handle_ui_message(UiToHost::DownloadGemmaAssets {
            include_projector: true,
        });
        let dl_cancel = dl_eff
            .iter()
            .find_map(|e| match e {
                HostEffect::StartGemmaDownload {
                    include_projector: true,
                    mirror: _,
                    cancel,
                } => Some(Arc::clone(cancel)),
                _ => None,
            })
            .expect("expected StartGemmaDownload effect");
        let prog_eff =
            core.handle_gemma_download_progress(Some(45), "Downloading text model".to_string());
        assert!(prog_eff.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                if s.gemma_status.downloading && s.gemma_status.download_progress_pct == Some(45)
        )));
        let _ = core.handle_ui_message(UiToHost::CancelGemmaDownload);
        assert!(dl_cancel.load(Ordering::Acquire));
        let done_eff = core.handle_gemma_download_finished(Err("cancelled".into()), true);
        assert!(done_eff.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                if !s.gemma_status.downloading && s.gemma_status.download_progress_pct.is_none()
        )));

        // Gemma index start -> finish state transitions.
        let idx_eff = core.handle_ui_message(UiToHost::TriggerGemmaIndex);
        assert!(
            idx_eff
                .iter()
                .any(|e| matches!(e, HostEffect::TriggerGemmaIndex))
        );
        let idx_done = core.handle_gemma_index_finished(Ok((12, 4)));
        assert!(idx_done.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                if !s.gemma_status.indexing
                    && s.gemma_status
                        .status_message
                        .as_deref()
                        .is_some_and(|m| m.contains("12"))
        )));

        // Updater state machine: unverified launch blocked -> check -> download -> verified launch.
        let blocked_launch = core.handle_ui_message(UiToHost::LaunchVerifiedUpdate);
        assert!(blocked_launch.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
        )));
        let check_eff = core.handle_ui_message(UiToHost::CheckForUpdates);
        assert!(
            check_eff
                .iter()
                .any(|e| matches!(e, HostEffect::CheckForUpdates))
        );

        let fake_installer = temp.0.join("Lumen-Setup-1.1.0.exe");
        fs::write(&fake_installer, b"installer").unwrap();
        let sha = "a".repeat(64);
        let manifest = WindowsReleaseManifest {
            version: "1.1.0".to_string(),
            build: "1100".to_string(),
            url: "https://github.com/Surfire/Lumen/releases/download/v1.1.0/Lumen-Setup-1.1.0.exe"
                .to_string(),
            sha256: sha.clone(),
            size: 9,
            notes: "Release notes".to_string(),
        };
        let avail_eff = core.handle_update_check_completed(UpdateCheckOutcome::Available(manifest));
        assert!(avail_eff.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                if s.update_status.state == "available"
                    && s.update_status.latest_version.as_deref() == Some("1.1.0")
        )));

        let dl_upd = core.handle_ui_message(UiToHost::DownloadVerifiedUpdate);
        assert!(dl_upd.iter().any(|e| matches!(
            e,
            HostEffect::DownloadVerifiedUpdate { dest_dir, .. } if dest_dir.ends_with("Updates")
        )));
        let dl_done = core.handle_update_download_completed(Ok(fake_installer.clone()));
        assert!(dl_done.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                if s.update_status.state == "downloaded" && s.update_status.sha256_verified
        )));
        let launch_ok = core.handle_ui_message(UiToHost::LaunchVerifiedUpdate);
        assert!(launch_ok.iter().any(|e| matches!(
            e,
            HostEffect::LaunchVerifiedUpdate { path, expected_sha256 }
                if *path == fake_installer && *expected_sha256 == sha
        )));

        let rel_eff = core.handle_ui_message(UiToHost::OpenReleasesPage);
        assert!(rel_eff.iter().any(|e| matches!(
            e,
            HostEffect::OpenUrl(url) if url == RELEASES_PAGE_URL
        )));
    }

    #[test]
    fn windows_uat_regressions_cover_hotkey_quick_switch_shell_filter_and_context_l10n() {
        let temp = create_smoke_temp_dir().unwrap();
        let mut core = make_host_core(&temp.0);

        // 1. SetHotKey updates SettingsSnapshot immediately BEFORE RebindHotKey runs and rejects invalid hotkeys.
        let invalid = core.handle_ui_message(UiToHost::SetHotKey {
            modifiers: 0,
            vk: b'K' as u32,
        });
        assert!(invalid.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
        )));
        assert!(
            !invalid
                .iter()
                .any(|e| matches!(e, HostEffect::RebindHotKey(_)))
        );

        let valid = core.handle_ui_message(UiToHost::SetHotKey {
            modifiers: 0x0002,
            vk: 0x20,
        });
        let snap_pos = valid
            .iter()
            .position(|e| {
                matches!(
                    e,
                    HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                        if s.hotkey_modifiers == 0x0002
                            && s.hotkey_vk == 0x20
                            && s.hotkey_status.as_ref().is_some_and(|st| st.shortcut == "Ctrl+Space")
                )
            })
            .expect("SetHotKey must push updated SettingsSnapshot with Ctrl+Space");
        let rebind_pos = valid
            .iter()
            .position(|e| {
                matches!(
                    e,
                    HostEffect::RebindHotKey(cfg) if cfg.modifiers == 0x0002 && cfg.vk == 0x20
                )
            })
            .expect("SetHotKey must emit RebindHotKey");
        assert!(
            snap_pos < rebind_pos,
            "SettingsSnapshot must precede RebindHotKey so live registration has the final say"
        );

        // 2. Shell/taskbar/tray classes are filtered so tray clicks preserve previous user window.
        for shell_cls in [
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
            "NotifyIconOverflowWindow",
            "TopLevelWindowForOverflowXamlIsland",
            "Progman",
            "WorkerW",
            "#32768",
        ] {
            assert!(
                is_ignored_shell_window_class(shell_cls),
                "expected ignored shell class {shell_cls}"
            );
        }
        for app_cls in [
            "#32770",
            "Chrome_WidgetWin_1",
            "Notepad",
            "ApplicationFrameWindow",
        ] {
            assert!(
                !is_ignored_shell_window_class(app_cls),
                "unexpectedly ignored app class {app_cls}"
            );
        }

        // 3. QuickSwitchSelect transfers dialog focus while Lumen still holds foreground lock, then hides Lumen.
        let _ = core.prepare_for_show();
        let qs = core.handle_ui_message(UiToHost::QuickSwitchSelect {
            path: temp.0.display().to_string(),
            is_dir: true,
        });
        let exec_pos = qs
            .iter()
            .position(|e| matches!(e, HostEffect::ExecuteQuickSwitch { .. }))
            .expect("QuickSwitchSelect must emit ExecuteQuickSwitch");
        let hide_pos = qs
            .iter()
            .position(|e| matches!(e, HostEffect::HidePanel))
            .expect("QuickSwitchSelect must emit HidePanel");
        assert!(
            exec_pos < hide_pos,
            "ExecuteQuickSwitch must hand off foreground lock BEFORE trailing HidePanel"
        );

        // 4. Ctrl+K context menu uses localized Chinese labels when locale is zh-CN.
        let _ = core.handle_ui_message(UiToHost::SetLocale {
            locale: Some("zh-CN".to_string()),
        });
        core.results = vec![ResultRow {
            id: "f-zh".to_string(),
            title: "note.txt".to_string(),
            subtitle: r"C:\Users\alice\note.txt".to_string(),
            path: Some(r"C:\Users\alice\note.txt".to_string()),
            kind: ResultKind::File,
            availability: Some("local".to_string()),
            category_badge: Some("TXT".to_string()),
            icon_data_uri: None,
            symbol: None,
            snippet: None,
            has_preview: true,
            highlight_ranges: Vec::new(),
        }];
        core.selected_index = 0;
        let menu_zh = core.handle_ui_message(UiToHost::ToggleContextMenu);
        assert!(menu_zh.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items })
                if items.iter().any(|i| i.label == "打开")
                    && items.iter().any(|i| i.label == "在资源管理器中显示")
                    && !items.iter().any(|i| i.label == "Reveal in Explorer")
        )));
    }

    #[test]
    fn wave_a_regressions_zero_hydration_selection_ai_updates_and_layout() {
        let temp = create_smoke_temp_dir().unwrap();
        let mut core = make_host_core(&temp.0);

        // 1. CloseInlinePreview & ToggleInlinePreview on Placeholder NEVER hydrate.
        let cloud_doc = temp.0.join("OneDrive").join("Specs.docx");
        fs::create_dir_all(cloud_doc.parent().unwrap()).unwrap();
        fs::write(&cloud_doc, b"placeholder").unwrap();
        core.overlay = OverlayState::InlinePreview {
            path: cloud_doc.display().to_string(),
        };
        core.preview_state = PreviewUiState::Placeholder {
            name: "Specs.docx".to_string(),
            path: cloud_doc.display().to_string(),
            provider: "OneDrive".to_string(),
        };
        let toggled_placeholder = core.handle_ui_message(UiToHost::ToggleInlinePreview);
        assert!(
            !toggled_placeholder
                .iter()
                .any(|e| matches!(e, HostEffect::StartPreviewHydration { .. })),
            "ToggleInlinePreview on an open placeholder MUST NOT hydrate"
        );
        assert!(toggled_placeholder.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state: PreviewUiState::Hidden
            })
        )));

        // CloseInlinePreview always closes safely without hydrating.
        core.overlay = OverlayState::InlinePreview {
            path: cloud_doc.display().to_string(),
        };
        core.preview_state = PreviewUiState::Placeholder {
            name: "Specs.docx".to_string(),
            path: cloud_doc.display().to_string(),
            provider: "OneDrive".to_string(),
        };
        let closed_inline = core.handle_ui_message(UiToHost::CloseInlinePreview);
        assert!(
            !closed_inline
                .iter()
                .any(|e| matches!(e, HostEffect::StartPreviewHydration { .. }))
        );
        assert!(closed_inline.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state: PreviewUiState::Hidden
            })
        )));

        // Opening inline preview via ToggleInlinePreview (Ctrl+Y) uses allow_cloud_download=true (explicit request).
        let note_file = temp.0.join("local.txt");
        fs::write(&note_file, b"hello").unwrap();
        core.results = vec![
            ResultRow {
                id: "f1".to_string(),
                title: "local.txt".to_string(),
                subtitle: temp.0.display().to_string(),
                path: Some(note_file.display().to_string()),
                kind: ResultKind::File,
                availability: Some("local".to_string()),
                category_badge: Some("TXT".to_string()),
                icon_data_uri: None,
                symbol: None,
                snippet: None,
                has_preview: true,
                highlight_ranges: Vec::new(),
            },
            ResultRow {
                id: "f2".to_string(),
                title: "disk.iso".to_string(),
                subtitle: temp.0.display().to_string(),
                path: Some(
                    temp.0
                        .join("OneDrive")
                        .join("disk.iso")
                        .display()
                        .to_string(),
                ),
                kind: ResultKind::File,
                availability: Some("placeholder".to_string()),
                category_badge: Some("ISO".to_string()),
                icon_data_uri: None,
                symbol: None,
                snippet: None,
                has_preview: false,
                highlight_ranges: Vec::new(),
            },
        ];
        core.selected_index = 0;

        // 2. MoveSelection emits lightweight PushSelectionUpdate (no StateUpdate rebuild).
        let move_eff = core.handle_ui_message(UiToHost::MoveSelection { delta: 1 });
        assert_eq!(core.selected_index, 1);
        assert!(
            move_eff
                .iter()
                .any(|e| matches!(e, HostEffect::PushSelectionUpdate(1)))
        );
        assert!(
            !move_eff
                .iter()
                .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::StateUpdate { .. })))
        );

        // 3. OpenFloatingPreview on unsupported extension (.iso/.exe/.dll/.bin) returns Unavailable without hydration.
        let float_iso = core.handle_ui_message(UiToHost::OpenFloatingPreview);
        assert!(
            !float_iso
                .iter()
                .any(|e| matches!(e, HostEffect::StartPreviewHydration { .. }))
        );
        assert!(float_iso.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state: PreviewUiState::Unavailable { .. }
            })
        )));

        // 4. EmptyRecycleBin emits off-borrow HostEffect::EmptyRecycleBin.
        let trash_eff = core.handle_ui_message(UiToHost::RunContextAction {
            action_id: "system:empty_trash".to_string(),
            path: "system:empty_trash".to_string(),
        });
        assert!(
            trash_eff
                .iter()
                .any(|e| matches!(e, HostEffect::EmptyRecycleBin))
        );
        assert!(trash_eff.iter().any(|e| matches!(e, HostEffect::HidePanel)));

        // 5. AI CancelAiPrompt emits "cancelled" + ResizePanel, and DismissCard resets card height.
        let cancel_ai = core.handle_ui_message(UiToHost::CancelAiPrompt);
        assert!(cancel_ai.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::AiStreamUpdate(st)) if st.status == "cancelled"
        )));
        assert!(
            cancel_ai
                .iter()
                .any(|e| matches!(e, HostEffect::ResizePanel))
        );

        core.set_script_card_open(true);
        let dismiss = core.handle_ui_message(UiToHost::DismissCard);
        assert!(dismiss.iter().any(|e| matches!(e, HostEffect::ResizePanel)));

        // 6. SetAutoCheckUpdates persists & silent startup update check stays quiet on UpToDate/Error.
        let auto_off = core.handle_ui_message(UiToHost::SetAutoCheckUpdates { enabled: false });
        assert!(!core.settings().auto_check_updates);
        assert!(auto_off.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s)) if !s.auto_check_updates
        )));
        let silent_up_to_date = core.handle_update_check_completed_with_mode(
            UpdateCheckOutcome::UpToDate {
                latest: "0.8.0-rc.1".to_string(),
                current: "0.8.0-rc.1".to_string(),
            },
            true,
        );
        assert!(
            !silent_up_to_date
                .iter()
                .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::Toast { .. })))
        );
        let silent_err = core.handle_update_check_completed_with_mode(
            UpdateCheckOutcome::Error("timeout".into()),
            true,
        );
        assert!(silent_err.is_empty());

        // 7. Closed SettingsWindow skips SettingsSnapshot pushes; RequestSettingsSnapshot still responds.
        core.set_settings_window_visible(false);
        let hidden_prog = core.handle_gemma_download_finished(Ok(()), false);
        assert!(
            !hidden_prog
                .iter()
                .any(|e| matches!(e, HostEffect::SendToSettings(HostToUi::SettingsSnapshot(_))))
        );

        // 8. Hotkey rollback restores prior hotkey & emits error toast.
        let prev_hk = HotKeyConfig {
            modifiers: 0x0002,
            vk: 0x20,
        };
        let rollback = core.handle_hotkey_rebind_failed(
            prev_hk,
            HotKeyStatus {
                active: true,
                shortcut: prev_hk.format_shortcut(),
                conflict: None,
            },
            "Conflict".to_string(),
        );
        assert_eq!(core.hotkey_config(), prev_hk);
        assert!(rollback.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
        )));

        // 9. Resize geometry preserves horizontal anchor and clamps inside rcWork, and launch command uses --background.
        let (rx, ry, rw, rh) = compute_resized_window_rect(
            (0, 0, 1280, 720),
            Some(((1280 - 680) / 2, 600, 680)),
            (860, 500),
            96,
        );
        assert_eq!(rw, 860);
        assert_eq!(rh, 500);
        assert_eq!(rx, (1280 - 860) / 2);
        assert!(rx >= 0 && rx + rw <= 1280);
        assert!(ry >= 0 && ry + rh <= 720);
        assert_eq!(
            format_launch_at_login_command(Path::new(r"C:\Program Files\Lumen\lumen-win.exe")),
            r#""C:\Program Files\Lumen\lumen-win.exe" --background"#
        );
    }

    #[test]
    fn wave_b_async_two_lane_search_icons_patched_and_stale_gen_drops() {
        let temp = create_smoke_temp_dir().unwrap();
        let mut core = make_host_core(&temp.0);

        let sample_file = temp.0.join("quarterly-report.txt");
        fs::write(&sample_file, b"quarterly revenue summary").unwrap();
        core.engine().index_directory(&temp.0, true).unwrap();
        let _ = core.engine().reload();

        let eff = core.handle_ui_message(UiToHost::QueryChanged {
            query: "quarterly".to_string(),
            scope_stack: Vec::new(),
            mode: None,
        });
        let sched_gen = eff
            .iter()
            .find_map(|e| match e {
                HostEffect::ScheduleAsyncSearch { generation, .. } => Some(*generation),
                _ => None,
            })
            .expect("QueryChanged should schedule async Lane 2 / icon search");
        assert_eq!(sched_gen, core.search_gen_handle().load(Ordering::Acquire));

        let target_row_id = core
            .results
            .iter()
            .find(|r| r.title.contains("quarterly-report.txt"))
            .map(|r| r.id.clone())
            .expect("Lane 1 NameFast should return matching file immediately");

        // Stale icon patch and stale ResultsReady from an older generation MUST be ignored.
        let stale_patch = core.handle_search_worker_event(SearchWorkerEvent::IconsPatched {
            generation: sched_gen.saturating_sub(1),
            icons: vec![(
                target_row_id.clone(),
                "data:image/png;base64,AAAA".to_string(),
            )],
        });
        assert!(stale_patch.is_empty());

        let stale_results = core.handle_search_worker_event(SearchWorkerEvent::ResultsReady {
            generation: sched_gen.saturating_sub(1),
            rows: Vec::new(),
        });
        assert!(stale_results.is_empty());
        assert!(!core.results.is_empty());

        // Matching generation IconsPatched updates row icon_data_uri in-place and emits HostToUi::IconsPatched.
        let patched = core.handle_search_worker_event(SearchWorkerEvent::IconsPatched {
            generation: sched_gen,
            icons: vec![(
                target_row_id.clone(),
                "data:image/png;base64,BBBB".to_string(),
            )],
        });
        assert!(patched.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::IconsPatched { icons })
                if icons.len() == 1 && icons[0].0 == target_row_id
        )));
        assert_eq!(
            core.results
                .iter()
                .find(|r| r.id == target_row_id)
                .and_then(|r| r.icon_data_uri.as_deref()),
            Some("data:image/png;base64,BBBB")
        );
    }

    #[test]
    fn wave_b_async_preview_dispatch_pdf_page_and_floating_placeholder_guard() {
        let temp = create_smoke_temp_dir().unwrap();
        let mut core = make_host_core(&temp.0);

        let pdf_like = temp.0.join("handbook.pdf");
        fs::write(&pdf_like, b"%PDF-1.4\n").unwrap();
        core.results = vec![ResultRow {
            id: "pdf1".to_string(),
            title: "handbook.pdf".to_string(),
            subtitle: temp.0.display().to_string(),
            path: Some(pdf_like.display().to_string()),
            kind: ResultKind::File,
            availability: Some("placeholder".to_string()),
            category_badge: Some("PDF".to_string()),
            icon_data_uri: None,
            symbol: None,
            snippet: None,
            has_preview: true,
            highlight_ranges: Vec::new(),
        }];
        core.selected_index = 0;

        // Explicit OpenFloatingPreview (Space) sets allow_cloud_download = true (macOS parity).
        let float_effs = core.handle_ui_message(UiToHost::OpenFloatingPreview);
        let (float_gen, float_path, allow_dl) = float_effs
            .iter()
            .find_map(|e| match e {
                HostEffect::StartPreviewRender {
                    generation,
                    path,
                    floating: true,
                    allow_cloud_download,
                    ..
                } => Some((*generation, path.clone(), *allow_cloud_download)),
                _ => None,
            })
            .expect("OpenFloatingPreview must emit async StartPreviewRender");
        assert!(
            allow_dl,
            "Explicit Space/OpenFloatingPreview sets allow_cloud_download = true"
        );
        assert!(float_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state: PreviewUiState::Loading { .. }
            })
        )));

        // When worker returns Placeholder with allow_cloud_download=false, HostCore MUST show confirmation, not hydrate.
        let placeholder_effs = core.handle_preview_render_completed(PreviewRenderResultMsg {
            generation: float_gen,
            path: float_path.clone(),
            floating: true,
            allow_cloud_download: false,
            outcome: PreviewOutcome::Placeholder {
                name: "handbook.pdf".to_string(),
                path: float_path,
                provider: "OneDrive".to_string(),
            },
        });
        assert!(
            !placeholder_effs
                .iter()
                .any(|e| matches!(e, HostEffect::StartPreviewHydration { .. }))
        );
        assert!(placeholder_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state: PreviewUiState::Placeholder { .. }
            })
        )));

        // PreviewPdfPage dispatches StartPreviewRender with the requested page and drops stale completions.
        let page_effs = core.handle_ui_message(UiToHost::PreviewPdfPage { page: 4 });
        let page_gen = page_effs
            .iter()
            .find_map(|e| match e {
                HostEffect::StartPreviewRender {
                    generation,
                    page: 4,
                    ..
                } => Some(*generation),
                _ => None,
            })
            .expect("PreviewPdfPage must dispatch StartPreviewRender with page=4");
        assert!(
            core.handle_preview_render_completed(PreviewRenderResultMsg {
                generation: page_gen.saturating_sub(1),
                path: pdf_like.display().to_string(),
                floating: false,
                allow_cloud_download: false,
                outcome: PreviewOutcome::Unavailable {
                    path: pdf_like.display().to_string(),
                    reason: "stale".to_string(),
                },
            })
            .is_empty()
        );
    }

    #[test]
    fn wave_b_deferred_startup_frecency_selection_passthrough_and_zh_l10n() {
        let temp = create_smoke_temp_dir().unwrap();
        let db_path = temp.0.join("lumen.db");
        let settings_path = temp.0.join("settings.json");
        let settings = WinSettings {
            locale: Some("zh-CN".to_string()),
            scripts_enabled: true,
            ..WinSettings::default()
        };
        let engine = EngineHandle::open(&db_path).unwrap();

        let mut core = HostCore::new_deferred_discovery(
            engine,
            settings,
            settings_path,
            Box::new(NoopDialogAdapter),
            false,
            "zh-CN".to_string(),
        );
        assert!(core.apps_handle().entries().is_empty());

        // Async startup discovery refreshes apps & scripts cleanly.
        let catalog = AppCatalog::new(vec![crate::apps::AppEntry {
            id: "wechat".to_string(),
            name: "微信".to_string(),
            launch_path: PathBuf::from(r"C:\Apps\WeChat.exe"),
            ..Default::default()
        }]);
        core.refresh_apps(catalog);
        assert_eq!(core.apps_handle().entries().len(), 1);

        let script_dir = temp.0.join("scripts");
        fs::create_dir_all(&script_dir).unwrap();
        let script_file = script_dir.join("selected.bat");
        fs::write(&script_file, "@echo off\r\necho %LUMEN_SELECTED_PATHS%\r\n").unwrap();
        core.update_scripts_catalog(ScriptCatalog::scan(Some(&script_dir)));

        // Captured SelectedFiles forwards into HostEffect::RunScript.selected_paths.
        let file_a = temp.0.join("a.txt").display().to_string();
        let file_b = temp.0.join("b.txt").display().to_string();
        let _ = core.prepare_for_show_with_context(
            0,
            Some(CapturedContext::SelectedFiles {
                paths: vec![file_a.clone(), file_b.clone()],
                app_name: Some("Explorer".to_string()),
            }),
        );
        let script_id = core.scripts.views()[0].id.clone();
        let script_effs = core.handle_ui_message(UiToHost::RunContextAction {
            action_id: script_id.clone(),
            path: script_id,
        });
        assert!(script_effs.iter().any(|e| matches!(
            e,
            HostEffect::RunScript { selected_paths, .. }
                if selected_paths == &vec![file_a.clone(), file_b.clone()]
        )));

        // zh-CN localized toasts (e.g. missing snippet delete or AI provider remove).
        let del_snip = core.handle_ui_message(UiToHost::DeleteSnippet {
            id: "missing-id".to_string(),
        });
        assert!(del_snip.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast { message, is_error: true })
                if message == "未找到该短语"
        )));
    }

    struct MockOfflineGemmaDialog {
        selected: Option<PathBuf>,
    }

    impl OfflineGemmaDialogAdapter for MockOfflineGemmaDialog {
        fn pick_offline_gemma_file(&self) -> Option<PathBuf> {
            self.selected.clone()
        }
    }

    #[test]
    fn wave_c_embedding_config_test_and_offline_import_transitions() {
        let temp = create_smoke_temp_dir().unwrap();
        let mut core = make_host_core(&temp.0);
        let isolated_gemma = temp.0.join("Gemma2");
        core.gemma_home_override = Some(isolated_gemma.clone());

        // 1. SetEmbeddingConfig updates settings, persists, and emits localized toast + snapshot.
        let cfg_effs = core.handle_ui_message(UiToHost::SetEmbeddingConfig {
            backend: "local_openai".to_string(),
            local_openai_url: "http://127.0.0.1:11434/v1/".to_string(),
            local_openai_model: "nomic-embed-text".to_string(),
            gemma_mirror: "hf_mirror".to_string(),
        });
        assert!(cfg_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                if s.embedding_backend == "local_openai"
                    && s.local_openai_url == "http://127.0.0.1:11434/v1"
                    && s.local_openai_model == "nomic-embed-text"
                    && s.gemma_mirror == "hf_mirror"
        )));
        assert!(cfg_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast { message, is_error: false })
                if message == "已更新语义模型设置"
        )));

        // DownloadGemmaAssets propagates configured mirror (`hf_mirror`) into StartGemmaDownload.
        let dl_effs = core.handle_ui_message(UiToHost::DownloadGemmaAssets {
            include_projector: false,
        });
        assert!(dl_effs.iter().any(|e| matches!(
            e,
            HostEffect::StartGemmaDownload {
                include_projector: false,
                mirror,
                ..
            } if mirror == "hf_mirror"
        )));
        let _ = core.handle_gemma_download_finished(Err("cancelled".into()), true);

        // 2. TestLocalOpenAiEmbedding transitions pending -> success / failure + snapshot + toast.
        let test_req = core.handle_ui_message(UiToHost::TestLocalOpenAiEmbedding {
            url: "http://127.0.0.1:11434/v1".to_string(),
            model: "nomic-embed-text".to_string(),
        });
        assert!(test_req.iter().any(|e| matches!(
            e,
            HostEffect::TestLocalOpenAiEmbedding { url, model }
                if url == "http://127.0.0.1:11434/v1" && model == "nomic-embed-text"
        )));
        assert!(test_req.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                if s.local_openai_test_result.is_some()
        )));

        let test_ok = core.handle_local_openai_embedding_tested(Ok(768));
        assert!(test_ok.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                if s.local_openai_test_result
                    .as_deref()
                    .is_some_and(|m| m.contains("768"))
        )));
        assert!(test_ok.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast { message, is_error: false })
                if message.contains("768")
        )));

        let test_err = core.handle_local_openai_embedding_tested(Err("connection refused".into()));
        assert!(test_err.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast { message, is_error: true })
                if message.contains("connection refused")
        )));

        // 3. Mockable OfflineGemmaDialogAdapter + ImportOfflineGemmaFile transitions.
        let specs = parse_win32_filter_specs(OFFLINE_GEMMA_FILE_FILTER);
        assert_eq!(
            specs,
            vec![
                (
                    "Gemma Assets (*.gguf;*.zip)".to_string(),
                    "*.gguf;*.zip".to_string()
                ),
                ("All Files (*.*)".to_string(), "*.*".to_string()),
            ]
        );

        let pick_effs = core.handle_ui_message(UiToHost::ImportOfflineGemmaFile);
        assert!(
            pick_effs
                .iter()
                .any(|e| matches!(e, HostEffect::PickOfflineGemmaFile))
        );

        let cancelled_pick =
            core.pick_and_import_offline_gemma_with(&MockOfflineGemmaDialog { selected: None });
        assert!(cancelled_pick.is_empty());

        let chosen_src = temp.0.join("embeddinggemma-300M-Q4_K_M.gguf");
        let import_start = core.pick_and_import_offline_gemma_with(&MockOfflineGemmaDialog {
            selected: Some(chosen_src.clone()),
        });
        assert!(import_start.iter().any(|e| matches!(
            e,
            HostEffect::ImportOfflineGemmaFile { src_path, gemma_home }
                if src_path == &chosen_src && gemma_home == &isolated_gemma
        )));

        let import_ok = core.handle_offline_gemma_imported(Ok(OfflineGemmaImportKind::Model));
        assert!(import_ok.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                if s.gemma_status.status_message.is_some()
        )));
        assert!(import_ok.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast {
                is_error: false,
                ..
            })
        )));

        let import_err = core.handle_offline_gemma_imported(Err("SHA-256 mismatch".into()));
        assert!(import_err.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast { message, is_error: true })
                if message.contains("SHA-256 mismatch")
        )));
    }

    #[test]
    fn rc3_regressions_preview_toggle_deferred_shell_clear_query_discovery_quick_copy_and_update_channel()
     {
        let temp = create_smoke_temp_dir().unwrap();
        let mut core = make_host_core(&temp.0);

        let doc_a = temp.0.join("alpha.txt");
        let doc_b = temp.0.join("beta.txt");
        fs::write(&doc_a, b"alpha").unwrap();
        fs::write(&doc_b, b"beta").unwrap();

        let make_file_row = |id: &str, name: &str, path: &Path| ResultRow {
            id: id.to_string(),
            title: name.to_string(),
            subtitle: temp.0.display().to_string(),
            path: Some(path.display().to_string()),
            kind: ResultKind::File,
            availability: Some("local".to_string()),
            category_badge: Some("TXT".to_string()),
            icon_data_uri: None,
            symbol: None,
            snippet: None,
            has_preview: true,
            highlight_ranges: Vec::new(),
        };

        // 1. Ctrl+Y & Space set allow_cloud_download = true; passive MoveSelection stays false; second Space hides.
        core.results = vec![
            make_file_row("f1", "alpha.txt", &doc_a),
            make_file_row("f2", "beta.txt", &doc_b),
        ];
        core.selected_index = 0;

        let inline_effs = core.handle_ui_message(UiToHost::ToggleInlinePreview);
        assert!(inline_effs.iter().any(|e| matches!(
            e,
            HostEffect::StartPreviewRender {
                floating: false,
                allow_cloud_download: true,
                ..
            }
        )));

        let move_inline_effs = core.handle_ui_message(UiToHost::MoveSelection { delta: 1 });
        assert!(move_inline_effs.iter().any(|e| matches!(
            e,
            HostEffect::StartPreviewRender {
                floating: false,
                allow_cloud_download: false,
                ..
            }
        )));
        let _ = core.handle_ui_message(UiToHost::CloseInlinePreview);

        let float_open_effs = core.handle_ui_message(UiToHost::OpenFloatingPreview);
        assert!(float_open_effs.iter().any(|e| matches!(
            e,
            HostEffect::StartPreviewRender {
                floating: true,
                allow_cloud_download: true,
                ..
            }
        )));
        core.set_floating_preview_open(true);
        let move_float_effs = core.handle_ui_message(UiToHost::MoveSelection { delta: -1 });
        assert!(move_float_effs.iter().any(|e| matches!(
            e,
            HostEffect::StartPreviewRender {
                floating: true,
                allow_cloud_download: false,
                ..
            }
        )));
        let float_toggle_off = core.handle_ui_message(UiToHost::OpenFloatingPreview);
        assert!(!core.floating_preview_open());
        assert!(
            float_toggle_off
                .iter()
                .any(|e| matches!(e, HostEffect::HideFloatingPreview))
        );

        // 2. RunQuickAction copy_name / copy_path emits localized CopyText & keeps panel open.
        core.selected_index = 0;
        let copy_name_effs = core.handle_ui_message(UiToHost::RunQuickAction {
            action_id: "copy_name".to_string(),
        });
        assert!(
            !copy_name_effs
                .iter()
                .any(|e| matches!(e, HostEffect::HidePanel))
        );
        assert!(copy_name_effs.iter().any(|e| matches!(
            e,
            HostEffect::CopyText {
                text,
                toast_message: Some(toast),
            } if text == "alpha.txt" && toast == "已复制：alpha.txt"
        )));

        let copy_path_effs = core.handle_ui_message(UiToHost::RunQuickAction {
            action_id: "copy_path".to_string(),
        });
        assert!(
            !copy_path_effs
                .iter()
                .any(|e| matches!(e, HostEffect::HidePanel))
        );
        assert!(copy_path_effs.iter().any(|e| matches!(
            e,
            HostEffect::CopyText {
                text,
                toast_message: Some(toast),
            } if text == &doc_a.display().to_string() && toast.starts_with("已复制：")
        )));

        // 3. Ctrl+Enter (`alternate: true`) emits PerformShellAction("reveal") + HidePanel and clears query.
        core.query = "alpha".to_string();
        core.scope_stack = vec![ScopeBreadcrumb {
            path: temp.0.display().to_string(),
            name: "temp".to_string(),
        }];
        core.captured_context = Some(CapturedContext::ClipboardText {
            text: "clip".to_string(),
        });
        let prev_gen = core.search_gen_handle().load(Ordering::Acquire);
        let reveal_effs = core.handle_ui_message(UiToHost::Activate {
            index: 0,
            alternate: true,
        });
        assert!(reveal_effs.iter().any(|e| matches!(
            e,
            HostEffect::PerformShellAction { action_id, path }
                if action_id == "reveal" && path == &doc_a.display().to_string()
        )));
        assert!(
            reveal_effs
                .iter()
                .any(|e| matches!(e, HostEffect::HidePanel))
        );
        assert!(core.query.is_empty());
        assert!(core.scope_stack.is_empty());
        assert!(core.results.is_empty());
        assert!(core.captured_context.is_none());
        assert!(core.search_gen_handle().load(Ordering::Acquire) > prev_gen);

        // 4. ClosePanel / dismiss_transient_state also clears query & scope cleanly.
        core.query = "stale".to_string();
        core.scope_stack = vec![ScopeBreadcrumb {
            path: temp.0.display().to_string(),
            name: "temp".to_string(),
        }];
        let close_effs = core.handle_ui_message(UiToHost::ClosePanel);
        assert!(close_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::StateUpdate { query, scope_stack, .. })
                if query.is_empty() && scope_stack.is_empty()
        )));
        assert!(core.query.is_empty());
        assert!(core.scope_stack.is_empty());

        // 5. `?` discovery & FillQuery sets query, refreshes results, and emits StateUpdate + ResizePanel.
        let q_effs = core.handle_ui_message(UiToHost::QueryChanged {
            query: "？".to_string(),
            scope_stack: Vec::new(),
            mode: None,
        });
        assert!(
            !q_effs
                .iter()
                .any(|e| matches!(e, HostEffect::ScheduleAsyncSearch { .. })),
            "bare `？` must not schedule async Lane 2 file search"
        );
        let tr_idx = core
            .results
            .iter()
            .position(|r| r.kind == ResultKind::CommandHint && r.path.as_deref() == Some("tr "))
            .expect("expected `tr ` CommandHint row");
        let fill_effs = core.handle_ui_message(UiToHost::Activate {
            index: tr_idx,
            alternate: false,
        });
        assert_eq!(core.query, "tr ");
        assert_eq!(core.selected_index, 0);
        assert!(
            core.results
                .iter()
                .any(|r| r.kind == ResultKind::Translation)
        );
        assert!(fill_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::StateUpdate { query, .. }) if query == "tr "
        )));
        assert!(
            fill_effs
                .iter()
                .any(|e| matches!(e, HostEffect::ResizePanel))
        );

        // 6. SetUpdateChannel persists, resets update_status, and emits SettingsSnapshot + toast.
        core.update_status = UpdateStatusView {
            state: "available".to_string(),
            latest_version: Some("0.9.0".to_string()),
            ..UpdateStatusView::default()
        };
        let ch_effs = core.handle_ui_message(UiToHost::SetUpdateChannel {
            channel: UpdateChannel::Prerelease,
        });
        assert_eq!(core.settings().update_channel, UpdateChannel::Prerelease);
        assert_eq!(core.update_status, UpdateStatusView::default());
        assert!(ch_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                if s.update_channel == UpdateChannel::Prerelease
                    && s.update_status == UpdateStatusView::default()
        )));
        assert!(ch_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast {
                is_error: false,
                ..
            })
        )));
        let reloaded = WinSettings::load(&core.settings_path).unwrap();
        assert_eq!(reloaded.update_channel, UpdateChannel::Prerelease);
    }

    #[test]
    fn wave_rc4_shell_handlers_scripts_clipboard_and_gemma_snapshot_order() {
        let temp = create_smoke_temp_dir().unwrap();
        let mut core = make_host_core(&temp.0);

        // 1. handle_gemma_download_finished must set gemma_status_msg BEFORE pushing SettingsSnapshot.
        core.gemma_downloading = true;
        let dl_effs = core.handle_gemma_download_finished(Ok(()), false);
        let pushed_msg = dl_effs
            .iter()
            .find_map(|e| match e {
                HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s)) => {
                    s.gemma_status.status_message.clone()
                }
                _ => None,
            })
            .expect("SettingsSnapshot pushed with gemma_status.status_message");
        assert!(
            pushed_msg.contains("automatically") || pushed_msg.contains("自动启用"),
            "unexpected status_message: {pushed_msg}"
        );
        assert!(
            core.settings.gemma_semantic_enabled,
            "successful Gemma download should auto-enable semantic search"
        );
        assert!(
            dl_effs
                .iter()
                .any(|e| matches!(e, HostEffect::TriggerGemmaIndex)),
            "successful Gemma download should automatically kick off indexing"
        );

        let dl_err_effs =
            core.handle_gemma_download_finished(Err("network timeout".to_string()), false);
        let pushed_err_msg = dl_err_effs
            .iter()
            .find_map(|e| match e {
                HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s)) => {
                    s.gemma_status.status_message.clone()
                }
                _ => None,
            })
            .expect("SettingsSnapshot pushed with error status_message");
        assert!(pushed_err_msg.contains("network timeout"));

        // 2. SetExplorerQuicklookEnabled persists & updates SettingsSnapshot.
        let ql_effs =
            core.handle_ui_message(UiToHost::SetExplorerQuicklookEnabled { enabled: false });
        assert!(!core.settings().explorer_quicklook_enabled);
        assert!(ql_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                if !s.explorer_quicklook_enabled
        )));
        let reloaded = WinSettings::load(&core.settings_path).unwrap();
        assert!(!reloaded.explorer_quicklook_enabled);

        // 3. SetIndexingPaused & RestartWatcher update IndexStatusView.
        let pause_effs = core.handle_ui_message(UiToHost::SetIndexingPaused { paused: true });
        assert!(pause_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::StateUpdate { index_status, .. })
                if index_status.indexing_paused && index_status.watcher_state == "paused"
        )));
        let restart_effs = core.handle_ui_message(UiToHost::RestartWatcher);
        assert!(restart_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::StateUpdate { index_status, .. })
                if !index_status.indexing_paused
        )));

        // 4. RequestContentScopePreview emits HostEffect::RequestContentScopePreview & updates snapshot on completion.
        let preview_effs = core.handle_ui_message(UiToHost::RequestContentScopePreview {
            scope: IndexScopeView::default(),
        });
        assert!(
            preview_effs
                .iter()
                .any(|e| matches!(e, HostEffect::RequestContentScopePreview(_)))
        );
        let ready_effs = core.handle_content_scope_preview_ready(Ok(ContentScopePreviewView {
            total_files: 42,
            pdf: 12,
            ..ContentScopePreviewView::default()
        }));
        assert!(ready_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                if s.content_scope_preview.as_ref().is_some_and(|p| p.total_files == 42 && p.pdf == 12)
        )));

        // 5. OpenSnippetsWithPrefill populates pending_snippet_prefill and SaveSnippet clears it.
        let snip_effs = core.handle_ui_message(UiToHost::OpenSnippetsWithPrefill {
            content: "hello snippet".to_string(),
        });
        assert!(snip_effs.iter().any(|e| matches!(
            e,
            HostEffect::OpenSettingsWindow(Some(tab)) if tab == "snippets"
        )));
        assert!(snip_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                if s.pending_snippet_prefill.as_deref() == Some("hello snippet")
        )));
        let _ = core.handle_ui_message(UiToHost::SaveSnippet {
            id: None,
            title: "Greeting".to_string(),
            alias: "!greet".to_string(),
            content: "hello snippet".to_string(),
            pinned_to_home: false,
        });
        assert_eq!(core.settings_snapshot().pending_snippet_prefill, None);

        // 6. Clipboard StateUpdate includes clipboard_items only in clipboard mode.
        core.record_system_clipboard_change(201, false, Some("clipboard-needle".to_string()), None);
        let normal_effs = core.handle_ui_message(UiToHost::QueryChanged {
            query: "hello".to_string(),
            scope_stack: Vec::new(),
            mode: None,
        });
        assert!(normal_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::StateUpdate { panel_mode, clipboard_items, .. })
                if panel_mode == "search" && clipboard_items.is_empty()
        )));
        let cb_effs = core.handle_ui_message(UiToHost::QueryChanged {
            query: String::new(),
            scope_stack: Vec::new(),
            mode: Some("clipboard".to_string()),
        });
        assert!(cb_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::StateUpdate { panel_mode, clipboard_items, .. })
                if panel_mode == "clipboard" && clipboard_items.iter().any(|c| c.preview.contains("clipboard-needle"))
        )));

        // 6b. Clipboard image + single local image file auto-preview URL, split geometry, and Ctrl+Y/Space.
        let clip_img_path = temp.0.join("sample-clip.png");
        let clip_png = crate::clipboard::encode_png_rgba(4, 4, &[255u8; 64]).unwrap();
        fs::write(&clip_img_path, &clip_png).unwrap();
        core.record_system_clipboard_image(202, false, clip_png.clone(), None, None);
        core.record_system_clipboard_files(
            203,
            false,
            vec![clip_img_path.to_string_lossy().into_owned()],
            Some("Explorer".to_string()),
        );
        let cb_media_effs = core.handle_ui_message(UiToHost::QueryChanged {
            query: "cb".to_string(),
            scope_stack: Vec::new(),
            mode: None,
        });
        assert!(cb_media_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::StateUpdate { panel_mode, clipboard_items, .. })
                if panel_mode == "clipboard"
                    && clipboard_items.iter().any(|c| c.kind == "files" && c.image_data_uri.as_deref().is_some_and(|u| u.starts_with(PREVIEW_ORIGIN)))
                    && clipboard_items.iter().any(|c| c.kind == "image" && c.image_data_uri.as_deref().is_some_and(|u| u.starts_with(PREVIEW_ORIGIN)))
        )), "expected both image and single-image file clipboard items to get PREVIEW_ORIGIN preview URLs");

        let (cb_w, cb_h) = core.current_logical_size();
        assert!(
            cb_w >= 760,
            "clipboard split panel width should be >= 760, got {cb_w}"
        );
        assert!(cb_h >= PanelGeometry::HEADER_HEIGHT + PanelGeometry::FOOTER_HEIGHT + 340);

        // Selected item 0 is the copied PNG file -> Ctrl+Y opens inline preview.
        let cb_ctrl_y = core.handle_ui_message(UiToHost::ToggleInlinePreview);
        assert!(matches!(core.overlay, OverlayState::InlinePreview { .. }));
        assert!(cb_ctrl_y.iter().any(|e| matches!(
            e,
            HostEffect::StartPreviewRender { path, floating: false, .. }
                if path == &clip_img_path.to_string_lossy()
        )));
        let _ = core.handle_ui_message(UiToHost::ToggleInlinePreview);
        assert!(matches!(core.overlay, OverlayState::None));

        // Move selection to clipboard image item and press Space (OpenFloatingPreview).
        let _ = core.handle_ui_message(UiToHost::MoveSelection { delta: 1 });
        let cb_space = core.handle_ui_message(UiToHost::OpenFloatingPreview);
        assert!(
            cb_space
                .iter()
                .any(|e| matches!(e, HostEffect::StartPreviewRender { floating: true, .. }))
        );
        let _ = core.handle_ui_message(UiToHost::CloseFloatingPreview);

        // 7. ScriptEntry.argument prompts via ScriptArgumentPrompt when no inline arg was typed;
        //    SubmitScriptArgument dispatches RunScript; Silent & Compact modes do not force script_card_open.
        let script_dir = temp.0.join("rc4-scripts");
        fs::create_dir_all(&script_dir).unwrap();
        fs::write(
            script_dir.join("deploy.bat"),
            "@echo off\r\nrem @lumen.title Deploy\r\nrem @lumen.alias dep\r\nrem @lumen.mode silent\r\nrem @lumen.argument1 target env\r\necho deployed\r\n",
        )
        .unwrap();
        fs::write(
            script_dir.join("compact.bat"),
            "@echo off\r\nrem @lumen.title Compact\r\nrem @lumen.mode compact\r\necho ok-compact\r\n",
        )
        .unwrap();
        core.update_scripts_catalog(ScriptCatalog::scan(Some(&script_dir)));
        let deploy_id = core
            .scripts
            .entries()
            .iter()
            .find(|s| s.alias == "dep")
            .unwrap()
            .id
            .clone();
        let compact_id = core
            .scripts
            .entries()
            .iter()
            .find(|s| s.title == "Compact")
            .unwrap()
            .id
            .clone();

        core.query = "dep".to_string();
        let prompt_effs = core.handle_ui_message(UiToHost::RunContextAction {
            action_id: deploy_id.clone(),
            path: deploy_id.clone(),
        });
        assert!(prompt_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::ScriptArgumentPrompt { script_id, placeholder, .. })
                if script_id == &deploy_id && placeholder == "target env"
        )));
        assert!(
            !prompt_effs
                .iter()
                .any(|e| matches!(e, HostEffect::RunScript { .. }))
        );

        let submit_effs = core.handle_ui_message(UiToHost::SubmitScriptArgument {
            script_id: deploy_id.clone(),
            argument: "staging".to_string(),
        });
        assert!(submit_effs.iter().any(|e| matches!(
            e,
            HostEffect::RunScript { entry, argument, .. }
                if entry.id == deploy_id && argument.as_deref() == Some("staging")
        )));
        assert!(!core.script_card_open);

        let silent_out_effs = core.handle_script_output(
            ScriptMode::Silent,
            ScriptOutputView {
                script_id: deploy_id,
                title: "Deploy".to_string(),
                exit_code: 0,
                stdout: "deployed to staging".to_string(),
                stderr: String::new(),
                truncated: false,
            },
        );
        assert!(!core.script_card_open);
        assert!(silent_out_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast {
                is_error: false,
                ..
            })
        )));
        assert!(
            !silent_out_effs
                .iter()
                .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::ScriptOutput(_))))
        );

        let compact_ok_effs = core.handle_script_output(
            ScriptMode::Compact,
            ScriptOutputView {
                script_id: compact_id.clone(),
                title: "Compact".to_string(),
                exit_code: 0,
                stdout: "ok-compact".to_string(),
                stderr: String::new(),
                truncated: false,
            },
        );
        assert!(!core.script_card_open);
        assert!(compact_ok_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast { message, is_error: false })
                if message == "ok-compact"
        )));

        let compact_err_effs = core.handle_script_output(
            ScriptMode::Compact,
            ScriptOutputView {
                script_id: compact_id,
                title: "Compact".to_string(),
                exit_code: 1,
                stdout: String::new(),
                stderr: "boom".to_string(),
                truncated: false,
            },
        );
        assert!(core.script_card_open);
        assert!(
            compact_err_effs
                .iter()
                .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::ScriptOutput(_))))
        );

        // 8. OpenContextMenuAt selects index and opens context menu; FloatingPreviewReady emits FloatingPreviewUpdate.
        let _ = core.handle_ui_message(UiToHost::QueryChanged {
            query: "hello".to_string(),
            scope_stack: Vec::new(),
            mode: None,
        });
        if !core.results.is_empty() {
            let ctx_effs = core.handle_ui_message(UiToHost::OpenContextMenuAt { index: 0 });
            assert!(ctx_effs.iter().any(|e| matches!(
                e,
                HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, .. })
            )));
        }
        let fp_effs = core.handle_ui_message(UiToHost::FloatingPreviewReady);
        assert!(fp_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::FloatingPreviewUpdate { .. })
        )));

        // 9. Update check records last_update_check_at in SettingsSnapshot.
        let _ = core.handle_update_check_completed_with_mode(
            UpdateCheckOutcome::UpToDate {
                current: "0.8.0".to_string(),
                latest: "0.8.0".to_string(),
            },
            false,
        );
        assert!(core.settings_snapshot().last_update_check_at.is_some());
    }

    #[test]
    fn wave2a_quicklook_wiring_tray_state_and_context_actions() {
        let temp = create_smoke_temp_dir().unwrap();
        let mut core = make_host_core(&temp.0);

        // 1. Unified preview formats: inline & floating QuickLook accept .pptx/.zip/.mp4/.url/folders
        //    and reject .iso/.exe/.dll/.bin without hydration.
        let sample_dir = temp.0.join("DocsFolder");
        fs::create_dir_all(&sample_dir).unwrap();
        for name in [
            "deck.pptx",
            "bundle.zip",
            "clip.mp4",
            "link.url",
            "song.mp3",
        ] {
            let p = sample_dir.join(name);
            fs::write(&p, b"placeholder").unwrap();
            core.results = vec![ResultRow {
                id: format!("id-{name}"),
                title: name.to_string(),
                subtitle: sample_dir.display().to_string(),
                path: Some(p.display().to_string()),
                kind: ResultKind::File,
                availability: Some("local".to_string()),
                category_badge: None,
                icon_data_uri: None,
                symbol: None,
                snippet: None,
                has_preview: true,
                highlight_ranges: Vec::new(),
            }];
            core.selected_index = 0;
            let inline_effs = core.handle_ui_message(UiToHost::ToggleInlinePreview);
            assert!(
                inline_effs.iter().any(|e| matches!(
                    e,
                    HostEffect::StartPreviewRender {
                        floating: false,
                        ..
                    }
                )),
                "{name} should trigger inline StartPreviewRender"
            );
            let _ = core.handle_ui_message(UiToHost::CloseInlinePreview);

            let float_effs = core.handle_ui_message(UiToHost::OpenFloatingPreview);
            assert!(
                float_effs
                    .iter()
                    .any(|e| matches!(e, HostEffect::StartPreviewRender { floating: true, .. })),
                "{name} should trigger floating StartPreviewRender"
            );
            let _ = core.handle_ui_message(UiToHost::CloseInlinePreview);
            let _ = core.handle_ui_message(UiToHost::CloseFloatingPreview);
        }
        core.results = vec![ResultRow {
            id: "dir-row".to_string(),
            title: "DocsFolder".to_string(),
            subtitle: temp.0.display().to_string(),
            path: Some(sample_dir.display().to_string()),
            kind: ResultKind::File,
            availability: Some("local".to_string()),
            category_badge: Some("Folder".to_string()),
            icon_data_uri: None,
            symbol: Some("folder".to_string()),
            snippet: None,
            has_preview: true,
            highlight_ranges: Vec::new(),
        }];
        core.selected_index = 0;
        assert!(
            core.handle_ui_message(UiToHost::ToggleInlinePreview)
                .iter()
                .any(|e| matches!(
                    e,
                    HostEffect::StartPreviewRender {
                        floating: false,
                        ..
                    }
                ))
        );
        let _ = core.handle_ui_message(UiToHost::CloseInlinePreview);

        // 2. SetExplorerQuicklookEnabled emits SyncQuickLookHook(enabled).
        let hook_off =
            core.handle_ui_message(UiToHost::SetExplorerQuicklookEnabled { enabled: false });
        assert!(
            hook_off
                .iter()
                .any(|e| matches!(e, HostEffect::SyncQuickLookHook(false)))
        );
        let hook_on =
            core.handle_ui_message(UiToHost::SetExplorerQuicklookEnabled { enabled: true });
        assert!(
            hook_on
                .iter()
                .any(|e| matches!(e, HostEffect::SyncQuickLookHook(true)))
        );

        // 3. Explorer QuickLook opens floating window immediately on Loading/Unavailable/Downloading/Ready
        //    with from_explorer=true, without setting InlinePreview overlay.
        let iso_path = sample_dir.join("disk.iso");
        let ql_iso = core.open_explorer_quicklook_preview(iso_path.display().to_string());
        assert!(core.floating_preview_open());
        assert!(core.floating_preview_from_explorer());
        assert!(matches!(core.overlay, OverlayState::None));
        assert!(ql_iso.iter().any(|e| matches!(
            e,
            HostEffect::ShowFloatingPreview(PreviewUiState::Unavailable { .. })
        )));
        assert!(ql_iso.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::FloatingPreviewUpdate {
                state: PreviewUiState::Unavailable { .. },
                from_explorer: true,
                ..
            })
        )));

        let doc_path = sample_dir.join("report.pdf");
        fs::write(&doc_path, b"%PDF-1.7\n").unwrap();
        let ql_pdf = core.open_explorer_quicklook_preview(doc_path.display().to_string());
        let render_gen = ql_pdf
            .iter()
            .find_map(|e| match e {
                HostEffect::StartPreviewRender {
                    generation,
                    floating: true,
                    allow_cloud_download: true,
                    ..
                } => Some(*generation),
                _ => None,
            })
            .expect("expected Explorer QuickLook StartPreviewRender");
        assert!(ql_pdf.iter().any(|e| matches!(
            e,
            HostEffect::ShowFloatingPreview(PreviewUiState::Loading { .. })
        )));
        let ready_effs = core.handle_preview_render_completed(PreviewRenderResultMsg {
            generation: render_gen,
            path: doc_path.display().to_string(),
            floating: true,
            allow_cloud_download: true,
            outcome: PreviewOutcome::Ready(crate::protocol::PreviewPayload {
                title: "report.pdf".to_string(),
                path: doc_path.display().to_string(),
                format: "pdf".to_string(),
                token: "tok".to_string(),
                url: format!("{PREVIEW_ORIGIN}/doc/tok"),
                csp_nonce: "nonce".to_string(),
                viewport_height: 520,
                match_count: 0,
                sheet_names: Vec::new(),
                active_sheet: 0,
                current_page: 1,
                total_pages: 3,
            }),
        });
        assert!(ready_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::FloatingPreviewUpdate {
                state: PreviewUiState::Ready(_),
                from_explorer: true,
                ..
            })
        )));
        let page_effs = core.handle_ui_message(UiToHost::PreviewPdfPage { page: 2 });
        assert!(page_effs.iter().any(|e| matches!(
            e,
            HostEffect::StartPreviewRender {
                path,
                page: 2,
                floating: true,
                ..
            } if path == &doc_path.display().to_string()
        )));
        let close_effs = core.handle_ui_message(UiToHost::CloseFloatingPreview);
        assert!(
            close_effs
                .iter()
                .any(|e| matches!(e, HostEffect::HideFloatingPreview))
        );
        assert!(!core.floating_preview_open());
        assert!(!core.floating_preview_from_explorer());

        // 4. TrayMenuState reflects locale, IndexStatusView, and available update version.
        let idx_ready = crate::protocol::IndexStatusView {
            ready: true,
            total_items: 256,
            documents: 42,
            ..Default::default()
        };
        let upd_avail = UpdateStatusView {
            state: "available".to_string(),
            latest_version: Some("0.8.1".to_string()),
            ..Default::default()
        };
        let tray_zh = build_tray_menu_state(true, &idx_ready, &upd_avail);
        assert!(tray_zh.zh);
        assert!(tray_zh.status_line.contains("256"));
        assert_eq!(tray_zh.detail_line.as_deref(), Some("已索引正文 42 篇"));
        assert_eq!(tray_zh.update_available_version.as_deref(), Some("0.8.1"));

        let tray_en = build_tray_menu_state(
            false,
            &crate::protocol::IndexStatusView {
                indexing_paused: true,
                total_items: 10,
                watcher_state: "failed".to_string(),
                ..Default::default()
            },
            &UpdateStatusView::default(),
        );
        assert!(tray_en.status_line.contains("Indexing Paused"));
        assert_eq!(tray_en.detail_line.as_deref(), Some("File watcher error"));
        assert_eq!(tray_en.update_available_version, None);

        // 5. New context actions: search_in_parent, pin_folder, clipboard actions, snippet actions.
        let child_file = sample_dir.join("notes.txt");
        fs::write(&child_file, b"hello").unwrap();
        let parent_eff = core.handle_ui_message(UiToHost::RunContextAction {
            action_id: "search_in_parent".to_string(),
            path: child_file.display().to_string(),
        });
        assert_eq!(
            core.scope_stack.last().map(|s| s.path.as_str()),
            Some(sample_dir.to_string_lossy().as_ref())
        );
        assert!(
            parent_eff
                .iter()
                .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::StateUpdate { .. })))
        );

        let pin_eff = core.handle_ui_message(UiToHost::RunContextAction {
            action_id: "pin_folder".to_string(),
            path: sample_dir.display().to_string(),
        });
        assert!(
            core.settings
                .quick_switch_folders
                .iter()
                .any(|f| f.pinned && f.path == sample_dir.display().to_string())
        );
        assert!(pin_eff.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast {
                is_error: false,
                ..
            })
        )));
        let _unpin_eff = core.handle_ui_message(UiToHost::RunContextAction {
            action_id: "pin_folder".to_string(),
            path: sample_dir.display().to_string(),
        });
        assert!(
            !core
                .settings
                .quick_switch_folders
                .iter()
                .any(|f| f.path == sample_dir.display().to_string())
        );

        // Clipboard context actions: copy_clipboard, clipboard_toggle_pin, clipboard_save_snippet, clipboard_delete, clipboard_clear.
        core.record_system_clipboard_change(
            301,
            false,
            Some("first line\nsecond line".to_string()),
            None,
        );
        core.record_system_clipboard_change(302, false, Some("another clip".to_string()), None);
        let _ = core.handle_ui_message(UiToHost::QueryChanged {
            query: "cb ".to_string(),
            scope_stack: Vec::new(),
            mode: None,
        });
        assert!(core.results.len() >= 2);
        core.selected_index = 0;
        let first_id = core.results[0].id.clone();
        let first_path_text = core.results[0].path.clone().unwrap_or_default();

        let copy_cb = core.handle_ui_message(UiToHost::RunContextAction {
            action_id: "copy_clipboard".to_string(),
            path: first_path_text.clone(),
        });
        assert!(copy_cb.iter().any(|e| matches!(
            e,
            HostEffect::CopyText { text, .. } if text == "another clip"
        )));

        let _ = core.handle_ui_message(UiToHost::RunContextAction {
            action_id: "clipboard_toggle_pin".to_string(),
            path: first_path_text.clone(),
        });
        assert!(core.clipboard.get_item(&first_id).is_some_and(|i| i.pinned));

        let save_snip = core.handle_ui_message(UiToHost::RunContextAction {
            action_id: "clipboard_save_snippet".to_string(),
            path: first_path_text,
        });
        assert!(save_snip.iter().any(|e| matches!(
            e,
            HostEffect::OpenSettingsWindow(Some(tab)) if tab == "snippets"
        )));
        assert_eq!(
            core.settings_snapshot().pending_snippet_prefill.as_deref(),
            Some("another clip")
        );

        let _ = core.handle_ui_message(UiToHost::QueryChanged {
            query: "cb ".to_string(),
            scope_stack: Vec::new(),
            mode: None,
        });
        let unpinned_idx = core
            .results
            .iter()
            .position(|r| r.id != first_id)
            .expect("second unpinned clipboard row");
        core.selected_index = unpinned_idx;
        let unpinned_id = core.results[unpinned_idx].id.clone();
        let _ = core.handle_ui_message(UiToHost::RunContextAction {
            action_id: "clipboard_delete".to_string(),
            path: "first line\nsecond line".to_string(),
        });
        assert!(core.clipboard.get_item(&unpinned_id).is_none());

        core.record_system_clipboard_change(303, false, Some("temp unpinned".to_string()), None);
        let _ = core.handle_ui_message(UiToHost::RunContextAction {
            action_id: "clipboard_clear".to_string(),
            path: String::new(),
        });
        assert!(core.clipboard.get_item(&first_id).is_some());
        assert_eq!(core.clipboard.items.len(), 1);

        // Snippet context actions: copy_snippet, toggle_snippet_pin, manage_snippets.
        let _ = core.handle_ui_message(UiToHost::SaveSnippet {
            id: None,
            title: "Greeting".to_string(),
            alias: "!hi".to_string(),
            content: "Hello on {{date}}".to_string(),
            pinned_to_home: false,
        });
        let snip_id = core.snippets.all_views()[0].id.clone();
        let copy_snip = core.handle_ui_message(UiToHost::RunContextAction {
            action_id: "copy_snippet".to_string(),
            path: snip_id.clone(),
        });
        assert!(copy_snip.iter().any(|e| matches!(
            e,
            HostEffect::CopyText { text, .. } if text.starts_with("Hello on ") && !text.contains("{{date}}")
        )));

        let _ = core.handle_ui_message(UiToHost::RunContextAction {
            action_id: "toggle_snippet_pin".to_string(),
            path: snip_id.clone(),
        });
        assert!(
            core.snippets
                .get(&snip_id)
                .is_some_and(|s| s.pinned_to_home)
        );

        let manage_eff = core.handle_ui_message(UiToHost::RunContextAction {
            action_id: "manage_snippets".to_string(),
            path: snip_id,
        });
        assert!(manage_eff.iter().any(|e| matches!(
            e,
            HostEffect::OpenSettingsWindow(Some(tab)) if tab == "snippets"
        )));
    }

    #[test]
    fn inline_preview_selection_move_debounces_and_syncs_state_on_non_file_row() {
        let temp = create_smoke_temp_dir().unwrap();
        let mut core = make_host_core(&temp.0);
        let f1 = temp.0.join("a.docx");
        let f2 = temp.0.join("b.docx");
        fs::write(&f1, b"dummy").unwrap();
        fs::write(&f2, b"dummy").unwrap();

        core.results = vec![
            ResultRow {
                id: "f1".to_string(),
                kind: ResultKind::File,
                title: "a.docx".to_string(),
                subtitle: temp.0.display().to_string(),
                path: Some(f1.display().to_string()),
                availability: Some("local".to_string()),
                category_badge: None,
                icon_data_uri: None,
                symbol: None,
                snippet: None,
                has_preview: true,
                highlight_ranges: Vec::new(),
            },
            ResultRow {
                id: "f2".to_string(),
                kind: ResultKind::File,
                title: "b.docx".to_string(),
                subtitle: temp.0.display().to_string(),
                path: Some(f2.display().to_string()),
                availability: Some("local".to_string()),
                category_badge: None,
                icon_data_uri: None,
                symbol: None,
                snippet: None,
                has_preview: true,
                highlight_ranges: Vec::new(),
            },
            ResultRow {
                id: "app1".to_string(),
                kind: ResultKind::App,
                title: "Notepad".to_string(),
                subtitle: "App".to_string(),
                path: None,
                availability: None,
                category_badge: None,
                icon_data_uri: None,
                symbol: None,
                snippet: None,
                has_preview: false,
                highlight_ranges: Vec::new(),
            },
        ];
        core.selected_index = 0;

        // Direct Ctrl+Y toggle uses debounce_ms = 0 (instant open).
        let open_effs = core.handle_ui_message(UiToHost::ToggleInlinePreview);
        assert!(open_effs.iter().any(|e| matches!(
            e,
            HostEffect::StartPreviewRender {
                floating: false,
                debounce_ms: 0,
                ..
            }
        )));

        // ArrowDown to next file uses debounce_ms > 0 to coalesce rapid Word switching.
        let move_effs = core.handle_ui_message(UiToHost::MoveSelection { delta: 1 });
        assert!(move_effs.iter().any(|e| matches!(
            e,
            HostEffect::StartPreviewRender {
                floating: false,
                debounce_ms: 75,
                ..
            }
        )));

        // ArrowDown onto a non-file row emits Hidden + StateUpdate + ResizePanel so UI never spins.
        let non_file_effs = core.handle_ui_message(UiToHost::MoveSelection { delta: 1 });
        assert!(non_file_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state: PreviewUiState::Hidden
            })
        )));
        assert!(
            non_file_effs
                .iter()
                .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::StateUpdate { .. })))
        );
        assert!(
            non_file_effs
                .iter()
                .any(|e| matches!(e, HostEffect::ResizePanel))
        );
    }

    #[test]
    fn m5_rag_scoped_qa_emits_citations_and_citation_preview_jumps_to_pdf_page() {
        let temp = create_smoke_temp_dir().unwrap();
        let project = temp.0.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let pdf_path = project.join("manual.pdf");
        std::fs::write(&pdf_path, b"%PDF-1.4\n").unwrap();
        let pdf_str = pdf_path.to_string_lossy().into_owned();
        let pdf_norm = pdf_str.to_lowercase();

        let mut core = make_host_core(&temp.0);
        let db_path = core.engine.db_path().to_path_buf();
        let _ = lumen::scan(
            &db_path,
            &lumen::Scope {
                roots: vec![project.clone()],
                ..Default::default()
            },
        );
        let writer = rusqlite::Connection::open(&db_path).unwrap();
        let p1 = "Overview page.\n";
        let p2 = "Warranty page: battery replacement is covered for 24 months.\n";
        let full = format!("{p1}{p2}");
        let full_norm = full.to_lowercase();
        writer
            .execute(
                "INSERT OR REPLACE INTO item(id,path,display,kind,availability,name,full,initials,searchable_path,mtime)
                 VALUES(999,?1,'manual.pdf','file','local','manual.pdf','','',?2,500)",
                rusqlite::params![pdf_str, pdf_norm],
            )
            .unwrap();
        writer
            .execute(
                "INSERT OR REPLACE INTO document(id,body,normalized) VALUES(999,?1,?2)",
                rusqlite::params![full, full_norm],
            )
            .unwrap();
        writer
            .execute(
                "INSERT INTO content_fts(rowid,body) VALUES(999,?1)",
                rusqlite::params![full_norm],
            )
            .unwrap();
        writer
            .execute(
                "CREATE TABLE IF NOT EXISTS pdf_page(document_id INTEGER NOT NULL, page INTEGER NOT NULL, start_byte INTEGER NOT NULL, end_byte INTEGER NOT NULL, PRIMARY KEY(document_id, page))",
                [],
            )
            .unwrap();
        writer
            .execute(
                "INSERT OR REPLACE INTO pdf_page VALUES(999,1,0,?1),(999,2,?1,?2)",
                rusqlite::params![p1.len() as u32, full.len() as u32],
            )
            .unwrap();
        drop(writer);

        core.settings
            .ai_providers
            .push(crate::settings::AiProviderConfig {
                id: "local-test".to_string(),
                name: "Local Test".to_string(),
                base_url: "http://127.0.0.1:8000/v1".to_string(),
                model: "qwen3".to_string(),
                api_format: "openai_chat".to_string(),
            });
        core.settings.active_ai_provider_id = Some("local-test".to_string());
        core.scope_stack.push(ScopeBreadcrumb {
            path: project.to_string_lossy().into_owned(),
            name: "project".to_string(),
        });

        let effs = core.handle_ui_message(UiToHost::RunAiPrompt {
            mode: "qa".to_string(),
            text: "How long is battery replacement warranty?".to_string(),
            target_lang: None,
        });
        let found = effs.iter().find_map(|e| match e {
            HostEffect::StartAiPrompt {
                grounded_context,
                citations,
                rag_notice,
                ..
            } => Some((
                grounded_context.clone(),
                citations.clone(),
                rag_notice.clone(),
            )),
            _ => None,
        });
        let (grounded, citations, notice) = found.expect("must emit StartAiPrompt");
        assert!(
            grounded
                .as_deref()
                .unwrap_or("")
                .contains("[1] manual.pdf (P.2)")
        );
        assert_eq!(citations.len(), 1);
        assert_eq!(citations[0].pdf_page, Some(2));
        assert!(notice.is_some());

        let preview_effs = core.handle_ui_message(UiToHost::OpenCitationPreview {
            path: citations[0].path.clone(),
            query: "battery replacement".to_string(),
            pdf_page: citations[0].pdf_page,
        });
        assert!(preview_effs.iter().any(|e| matches!(
            e,
            HostEffect::StartPreviewRender {
                path,
                page: 2,
                floating: false,
                allow_cloud_download: false,
                ..
            } if *path == pdf_str
        )));
        assert!(
            core.ai_card_open,
            "AI card remains open beside citation inline preview"
        );

        // End-to-end UI flow: push_folder_scope -> query_changed("qa ...") -> activate(0)
        // must route to `ai:qa`, skip Lane 2 file search, and retrieve local files even in
        // an UNINDEXED folder with a summary question.
        let unindexed = temp.0.join("notes-unindexed");
        fs::create_dir_all(&unindexed).unwrap();
        fs::write(
            unindexed.join("plan.md"),
            "Sprint 9 goal: ship zero-hydration folder RAG Q&A on Windows and macOS.",
        )
        .unwrap();
        core.ai_card_open = false;
        core.overlay = OverlayState::None;
        core.scope_stack.clear();
        let _ = core.handle_ui_message(UiToHost::PushFolderScope {
            path: unindexed.to_string_lossy().into_owned(),
            name: "notes-unindexed".to_string(),
        });
        let scope_stack = core.scope_stack.clone();
        let _ = core.handle_ui_message(UiToHost::QueryChanged {
            query: "qa ".to_string(),
            scope_stack: scope_stack.clone(),
            mode: None,
        });
        assert_eq!(core.results.len(), 1);
        assert_eq!(core.results[0].id, "ai:qa");
        assert!(
            core.results[0].title.contains("notes-unindexed"),
            "scoped bare qa title should mention folder name: {:?}",
            core.results[0].title
        );

        let _ = core.handle_ui_message(UiToHost::QueryChanged {
            query: "qa 总结一下这个目录的核心内容".to_string(),
            scope_stack: scope_stack.clone(),
            mode: None,
        });
        assert_eq!(core.results.len(), 1);
        assert_eq!(core.results[0].id, "ai:qa");
        assert!(
            crate::search::plan_lane2_query(
                &crate::search::QueryState {
                    query: "qa 总结一下这个目录的核心内容".to_string(),
                    scope_stack,
                    mode: None,
                },
                &core.settings,
                None
            )
            .is_none(),
            "Lane 2 file search must not run for folder-scoped qa queries"
        );

        let activate_effs = core.handle_ui_message(UiToHost::Activate {
            index: 0,
            alternate: false,
        });
        let (unidx_grounded, unidx_cites) = activate_effs
            .iter()
            .find_map(|e| match e {
                HostEffect::StartAiPrompt {
                    grounded_context,
                    citations,
                    ..
                } => Some((grounded_context.clone(), citations.clone())),
                _ => None,
            })
            .expect("activating scoped ai:qa row must emit StartAiPrompt");
        assert_eq!(unidx_cites.len(), 1);
        assert_eq!(unidx_cites[0].name, "plan.md");
        assert!(
            unidx_grounded
                .as_deref()
                .unwrap_or("")
                .contains("zero-hydration folder RAG")
        );

        // Folder with only scanned PDF (empty text layer) + image yields a directory inventory citation
        // and clicking the citation opens the folder instead of failing preview.
        let media_dir = temp.0.join("scanned-rag-dir");
        fs::create_dir_all(&media_dir).unwrap();
        fs::write(media_dir.join("scan-cert.pdf"), b"%PDF-1.4\n%%EOF\n").unwrap();
        fs::write(media_dir.join("photo.jpg"), b"\xff\xd8\xff\xd9").unwrap();
        core.ai_card_open = false;
        core.scope_stack.clear();
        let _ = core.handle_ui_message(UiToHost::PushFolderScope {
            path: media_dir.to_string_lossy().into_owned(),
            name: "scanned-rag-dir".to_string(),
        });
        let inv_effs = core.handle_ui_message(UiToHost::RunAiPrompt {
            mode: "qa".to_string(),
            text: "总结一下目录内容".to_string(),
            target_lang: None,
        });
        let (inv_grounded, inv_cites) = inv_effs
            .iter()
            .find_map(|e| match e {
                HostEffect::StartAiPrompt {
                    grounded_context,
                    citations,
                    ..
                } => Some((grounded_context.clone(), citations.clone())),
                _ => None,
            })
            .expect("scanned/image folder RAG must emit StartAiPrompt");
        assert_eq!(inv_cites.len(), 1);
        assert_eq!(inv_cites[0].name, "scanned-rag-dir");
        assert!(
            inv_grounded
                .as_deref()
                .unwrap_or("")
                .contains("scan-cert.pdf")
        );
        let dir_click_effs = core.handle_ui_message(UiToHost::OpenCitationPreview {
            path: inv_cites[0].path.clone(),
            query: "总结一下目录内容".to_string(),
            pdf_page: None,
        });
        assert!(
            dir_click_effs.iter().any(|e| matches!(
                e,
                HostEffect::PerformShellAction { action_id, .. } if action_id == "open"
            )),
            "clicking a directory inventory citation must open the folder"
        );

        // Empty folder yields an explicit rag_notice rather than silent fallback.
        let empty_dir = temp.0.join("empty-rag-dir");
        fs::create_dir_all(&empty_dir).unwrap();
        core.ai_card_open = false;
        core.scope_stack.clear();
        let _ = core.handle_ui_message(UiToHost::PushFolderScope {
            path: empty_dir.to_string_lossy().into_owned(),
            name: "empty-rag-dir".to_string(),
        });
        let empty_effs = core.handle_ui_message(UiToHost::RunAiPrompt {
            mode: "qa".to_string(),
            text: "总结一下".to_string(),
            target_lang: None,
        });
        let empty_notice = empty_effs.iter().find_map(|e| match e {
            HostEffect::StartAiPrompt {
                grounded_context,
                citations,
                rag_notice,
                ..
            } => {
                assert!(grounded_context.is_none());
                assert!(citations.is_empty());
                rag_notice.clone()
            }
            _ => None,
        });
        assert!(
            empty_notice
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()),
            "empty folder RAG must surface an explicit notice"
        );
    }

    #[test]
    fn issue_31_run_as_admin_context_menu_dispatch_and_placeholder_guard() {
        let temp = create_smoke_temp_dir().unwrap();
        let mut core = make_host_core(&temp.0);
        let ps_path = r"C:\Users\alice\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Windows PowerShell\Windows PowerShell.lnk";
        core.results = vec![ResultRow {
            id: "app:powershell".to_string(),
            kind: ResultKind::App,
            title: "Windows PowerShell".to_string(),
            subtitle: "App".to_string(),
            path: Some(ps_path.to_string()),
            category_badge: Some("App".to_string()),
            availability: None,
            icon_data_uri: None,
            symbol: None,
            snippet: None,
            has_preview: false,
            highlight_ranges: Vec::new(),
        }];
        core.selected_index = 0;

        let menu = core.handle_ui_message(UiToHost::OpenContextMenuAt { index: 0 });
        assert!(
            menu.iter().any(|e| matches!(
                e,
                HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items })
                    if items.iter().any(|i| i.id == "run_as_admin" && i.shortcut.as_deref() == Some("Ctrl+Shift+Enter"))
            )),
            "right-clicking PowerShell app must expose run_as_admin context action"
        );

        let run_effs = core.handle_ui_message(UiToHost::RunContextAction {
            action_id: "run_as_admin".to_string(),
            path: ps_path.to_string(),
        });
        assert!(
            run_effs.iter().any(|e| matches!(e, HostEffect::HidePanel)),
            "run_as_admin must hide the launcher panel before UAC"
        );
        assert!(
            run_effs.iter().any(|e| matches!(
                e,
                HostEffect::PerformShellAction { action_id, path }
                    if action_id == "run_as_admin" && path == ps_path
            )),
            "run_as_admin must dispatch PerformShellAction(run_as_admin)"
        );

        // Online-only cloud placeholder executable MUST be blocked with an error toast, never hydrated.
        let cloud_exe = r"C:\Users\alice\OneDrive\setup.exe";
        core.results = vec![ResultRow {
            id: cloud_exe.to_string(),
            kind: ResultKind::File,
            title: "setup.exe".to_string(),
            subtitle: r"C:\Users\alice\OneDrive".to_string(),
            path: Some(cloud_exe.to_string()),
            category_badge: Some("File".to_string()),
            availability: Some("placeholder".to_string()),
            icon_data_uri: None,
            symbol: None,
            snippet: None,
            has_preview: false,
            highlight_ranges: Vec::new(),
        }];
        core.selected_index = 0;
        let blocked = core.handle_ui_message(UiToHost::RunContextAction {
            action_id: "run_as_admin".to_string(),
            path: cloud_exe.to_string(),
        });
        assert!(
            !blocked
                .iter()
                .any(|e| matches!(e, HostEffect::PerformShellAction { .. })),
            "cloud placeholder executable must never trigger PerformShellAction(run_as_admin)"
        );
        assert!(
            blocked.iter().any(|e| matches!(
                e,
                HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
            )),
            "blocked placeholder run_as_admin must surface an error toast"
        );
    }

    #[test]
    fn pr42_open_in_ai_lazy_submenu_back_and_copy_path_dispatch() {
        let root =
            std::env::temp_dir().join(format!("lumen-pr42-ai-submenu-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let project_dir = root.join("demo-project");
        std::fs::create_dir_all(&project_dir).unwrap();
        let readme = project_dir.join("README.md");
        std::fs::write(&readme, b"# demo\n").unwrap();

        let mut core = make_host_core(&root);
        core.settings.locale = Some("zh-Hans".to_string());
        core.locale = "zh-Hans".to_string();
        let readme_str = readme.to_string_lossy().into_owned();
        core.results = vec![ResultRow {
            id: readme_str.clone(),
            kind: ResultKind::File,
            title: "README.md".to_string(),
            subtitle: project_dir.to_string_lossy().into_owned(),
            path: Some(readme_str.clone()),
            category_badge: Some("Markdown".to_string()),
            availability: None,
            icon_data_uri: None,
            symbol: None,
            snippet: None,
            has_preview: true,
            highlight_ranges: Vec::new(),
        }];
        core.selected_index = 0;

        // 1. Main Ctrl+K menu shows a single lazy `open_in_ai_menu` entry instead of bloating top-level rows.
        let main_menu = core.handle_ui_message(UiToHost::OpenContextMenuAt { index: 0 });
        assert!(
            main_menu.iter().any(|e| matches!(
                e,
                HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items })
                    if items.iter().any(|i| i.id == "open_in_ai_menu" && i.label == "在 AI 工具中打开…")
                        && !items.iter().any(|i| i.id.starts_with("open_in_ai:"))
            )),
            "main context menu must show a single lazy open_in_ai_menu entry"
        );

        // 2. Activating `open_in_ai_menu` opens the secondary menu with `← 返回` at index 0.
        let sub_menu = core.handle_ui_message(UiToHost::RunContextAction {
            action_id: "open_in_ai_menu".to_string(),
            path: readme_str.clone(),
        });
        assert!(
            sub_menu.iter().any(|e| matches!(
                e,
                HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items })
                    if items.first().is_some_and(|i| i.id == "open_in_ai_back" && i.label == "← 返回")
            )),
            "open_in_ai_menu must open secondary menu starting with ← 返回"
        );

        // 3. Activating `open_in_ai_back` restores the original main context menu.
        let back_menu = core.handle_ui_message(UiToHost::RunContextAction {
            action_id: "open_in_ai_back".to_string(),
            path: readme_str.clone(),
        });
        assert!(
            back_menu.iter().any(|e| matches!(
                e,
                HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items })
                    if items.iter().any(|i| i.id == "open_in_ai_menu")
            )),
            "open_in_ai_back must restore main context menu"
        );

        // 4. Desktop copy-path AI client (`antigravity-app`) copies parent directory via internal CopyText + dispatches shell action.
        let launch_effs = core.handle_ui_message(UiToHost::RunContextAction {
            action_id: "open_in_ai:antigravity-app".to_string(),
            path: readme_str.clone(),
        });
        assert!(
            launch_effs.iter().any(|e| matches!(
                e,
                HostEffect::CopyText { text, .. }
                    if text.as_str() == project_dir.to_string_lossy().as_ref()
            )),
            "copy-path desktop AI tool must copy target parent directory via internal CopyText"
        );
        assert!(
            launch_effs.iter().any(|e| matches!(
                e,
                HostEffect::PerformShellAction { action_id, path }
                    if action_id == "open_in_ai:antigravity-app" && path.as_str() == readme_str.as_str()
            )),
            "open_in_ai:antigravity-app must dispatch PerformShellAction"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn per_monitor_panel_positions_restore_resize_and_reset_isolated() {
        let root = std::env::temp_dir().join(format!("lumen-win-pos-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let mut core = make_host_core(&root);
        let mon1 = r"display:\\.\DISPLAY1";
        let mon2 = r"display:\\.\DISPLAY2";

        let save1 = core.save_panel_position(mon1, 120, 160);
        assert!(save1.is_empty());
        let save2 = core.save_panel_position(mon2, 2240, 210);
        assert!(save2.is_empty());

        assert_eq!(core.saved_panel_position(mon1), Some((120, 160)));
        assert_eq!(core.saved_panel_position(mon2), Some((2240, 210)));

        // Restoring clamps saved positions safely inside target monitor work area.
        assert_eq!(
            compute_restored_panel_rect((0, 0, 1920, 1040), Some((120, 160)), (680, 400), 96),
            (120, 160, 680, 400)
        );
        assert_eq!(
            compute_restored_panel_rect((1920, 0, 3840, 1040), Some((5000, 210)), (680, 400), 96),
            (3840 - 680, 210, 680, 400)
        );

        // Resizing from 680 -> 860 preserves dragged horizontal center and clamps inside rcWork.
        // Center = 120 + 680 / 2 = 460 -> new left = 460 - 860 / 2 = 30.
        assert_eq!(
            compute_resized_window_rect((0, 0, 1920, 1040), Some((120, 160, 680)), (860, 460), 96),
            (30, 160, 860, 460)
        );
        // Dragged near left edge (x=20): center = 360 -> 360 - 430 = -70 -> clamps to work.left (0).
        assert_eq!(
            compute_resized_window_rect((0, 0, 1920, 1040), Some((20, 160, 680)), (860, 460), 96),
            (0, 160, 860, 460)
        );
        // Shrinking back from 860 -> 680 preserves center around x + 430.
        assert_eq!(
            compute_resized_window_rect((0, 0, 1920, 1040), Some((30, 160, 860)), (680, 400), 96),
            (120, 160, 680, 400)
        );

        // Resetting mon1 leaves mon2 untouched and persists cleanly.
        let _ = core.clear_panel_position(mon1);
        assert_eq!(core.saved_panel_position(mon1), None);
        assert_eq!(core.saved_panel_position(mon2), Some((2240, 210)));
        let reloaded = WinSettings::load(root.join("settings.json").as_path()).unwrap();
        assert!(!reloaded.saved_panel_positions.contains_key(mon1));
        assert_eq!(
            reloaded.saved_panel_positions.get(mon2),
            Some(&SavedPanelPosition { x: 2240, y: 210 })
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn start_file_drag_blocks_cloud_placeholder_and_allows_resident_file() {
        let root = std::env::temp_dir().join(format!("lumen-win-drag-core-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let local_file = root.join("design.pdf");
        std::fs::write(&local_file, b"%PDF-1.4\n").unwrap();
        let cloud_file = root.join("cloud-spec.pdf");
        std::fs::write(&cloud_file, b"stub").unwrap();

        let mut core = make_host_core(&root);
        core.results = vec![
            ResultRow {
                id: "local-1".to_string(),
                title: "design.pdf".to_string(),
                subtitle: root.to_string_lossy().into_owned(),
                path: Some(local_file.to_string_lossy().into_owned()),
                kind: ResultKind::File,
                availability: Some("local".to_string()),
                category_badge: Some("PDF".to_string()),
                icon_data_uri: None,
                symbol: Some("doc".to_string()),
                snippet: None,
                has_preview: true,
                highlight_ranges: Vec::new(),
            },
            ResultRow {
                id: "cloud-1".to_string(),
                title: "cloud-spec.pdf".to_string(),
                subtitle: root.to_string_lossy().into_owned(),
                path: Some(cloud_file.to_string_lossy().into_owned()),
                kind: ResultKind::File,
                availability: Some("placeholder".to_string()),
                category_badge: Some("Cloud".to_string()),
                icon_data_uri: None,
                symbol: Some("doc".to_string()),
                snippet: None,
                has_preview: false,
                highlight_ranges: Vec::new(),
            },
        ];

        let ok_effs = core.handle_ui_message(UiToHost::StartFileDrag { index: 0 });
        assert!(
            ok_effs
                .iter()
                .any(|e| matches!(e, HostEffect::StartFileDrag { path } if path == &local_file)),
            "resident file must emit HostEffect::StartFileDrag"
        );

        let cloud_effs = core.handle_ui_message(UiToHost::StartFileDrag { index: 1 });
        assert!(
            !cloud_effs
                .iter()
                .any(|e| matches!(e, HostEffect::StartFileDrag { .. })),
            "cloud placeholder MUST NOT emit StartFileDrag"
        );
        assert!(cloud_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
        )));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn migration_bundle_imports_and_exports_custom_quicklinks_roundtrip() {
        let root = std::env::temp_dir().join(format!("lumen-win-mig-ql-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let mut core = make_host_core(&root);
        let import_path = root.join("raycast-quicklinks.json");
        std::fs::write(
            &import_path,
            r#"[
              {"name":"Rust Docs","link":"https://docs.rs/?q={query}","keyword":"rs"},
              {"name":"Bad JS","link":"javascript:alert(1)","keyword":"evil"}
            ]"#,
        )
        .unwrap();

        let effs = core.handle_ui_message(UiToHost::ImportMigration {
            path: Some(import_path.to_string_lossy().into_owned()),
        });
        assert!(
            effs.iter().any(|e| matches!(
                e,
                HostEffect::SendToUi(HostToUi::Toast { message, is_error: false })
                    if message.contains("1 quicklinks") || message.contains("1 条快捷")
            )),
            "toast was: {effs:?}"
        );
        assert_eq!(core.settings.custom_quicklinks.len(), 1);
        assert_eq!(core.settings.custom_quicklinks[0].keyword, "rs");

        let export_path = root.join("exported-bundle.json");
        let exp_effs = core.handle_ui_message(UiToHost::ExportConfigBundle {
            path: Some(export_path.to_string_lossy().into_owned()),
        });
        assert!(exp_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast {
                is_error: false,
                ..
            })
        )));
        let exported = lumen::migrate::import_auto(&export_path).expect("parse exported bundle");
        assert_eq!(exported.quicklinks.len(), 1);
        assert_eq!(exported.quicklinks[0].keyword, "rs");
        assert_eq!(
            exported.quicklinks[0].url_template,
            "https://docs.rs/?q={query}"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pi_agent_host_core_sessions_memory_skills_promote_and_ai_command() {
        let temp = create_smoke_temp_dir().unwrap();
        let mut core = make_host_core(&temp.0);

        // 1. Unified `ai` command resolves identically to `qa` alias.
        let _ = core.handle_ui_message(UiToHost::QueryChanged {
            query: "ai inspect current workspace".to_string(),
            scope_stack: Vec::new(),
            mode: None,
        });
        assert!(
            core.results.iter().any(|r| r.id == "ai:qa"),
            "`ai <prompt>` must present the ai:qa command row"
        );

        // 2. Saving a provider with Anthropic Messages format propagates into active_agent_provider.
        let _ = core.handle_ui_message(UiToHost::SaveAiProvider {
            id: Some("claude-local".to_string()),
            name: "Anthropic Proxy".to_string(),
            base_url: "http://127.0.0.1:8787/v1".to_string(),
            model: "claude-test".to_string(),
            api_format: Some("anthropic_messages".to_string()),
            api_key: Some("sk-ant-test".to_string()),
            clear_api_key: false,
            set_active: true,
        });
        let active = core
            .active_agent_provider()
            .expect("active_agent_provider should resolve");
        assert_eq!(
            active.api_format,
            lumen::agent::types::ProviderApiFormat::AnthropicMessages
        );
        assert_eq!(active.api_key.as_deref(), Some("sk-ant-test"));

        // 3. OpenAgentWindow emits HostEffect::OpenAgentWindow.
        let open_effs = core.handle_ui_message(UiToHost::OpenAgentWindow {
            initial_prompt: None,
        });
        assert!(
            open_effs
                .iter()
                .any(|e| matches!(e, HostEffect::OpenAgentWindow { .. }))
        );

        // 4. Transparent file-based MEMORY.md and skills/*.md roundtrip via AgentRpc.
        let save_mem = core.handle_ui_message(UiToHost::AgentRpc {
            request_id: "r-mem".to_string(),
            payload_json: serde_json::json!({
                "op": "save_memory",
                "content": "- Prefer ripgrep and concise Chinese summaries"
            })
            .to_string(),
        });
        assert!(save_mem.iter().any(|e| matches!(
            e,
            HostEffect::SendToAgent(HostToUi::AgentRpcReply { request_id, error: None, .. })
                if request_id == "r-mem"
        )));
        let get_mem = core.handle_ui_message(UiToHost::AgentRpc {
            request_id: "r-mem-get".to_string(),
            payload_json: serde_json::json!({ "op": "get_memory" }).to_string(),
        });
        assert!(get_mem.iter().any(|e| matches!(
            e,
            HostEffect::SendToAgent(HostToUi::AgentRpcReply {
                request_id,
                result_json: Some(raw),
                error: None
            }) if request_id == "r-mem-get" && raw.contains("ripgrep")
        )));

        let save_skill = core.handle_ui_message(UiToHost::AgentRpc {
            request_id: "r-skill".to_string(),
            payload_json: serde_json::json!({
                "op": "save_skill",
                "slug": "rust-check",
                "title": "Rust Check",
                "description": "Run fmt and clippy",
                "body": "Run cargo fmt --check && cargo clippy."
            })
            .to_string(),
        });
        assert!(save_skill.iter().any(|e| matches!(
            e,
            HostEffect::SendToAgent(HostToUi::AgentRpcReply { request_id, error: None, .. })
                if request_id == "r-skill"
        )));

        // 5. PromoteQaToAgent persists transient snapshot into agent.db and opens AI window.
        core.set_last_transient_qa(Some(lumen::agent::types::TransientTurnSnapshot {
            prompt: "Summarize project structure".to_string(),
            answer: "The workspace contains src/, app/, and windows/.".to_string(),
            workspace_dir: Some(temp.0.to_string_lossy().into_owned()),
            provider_id: Some("claude-local".to_string()),
            model_id: Some("claude-test".to_string()),
            citations: Vec::new(),
            tool_runs: Vec::new(),
        }));
        let promote_effs = core.handle_ui_message(UiToHost::PromoteQaToAgent);
        assert!(
            promote_effs.iter().any(|e| matches!(
                e,
                HostEffect::OpenAgentWindow {
                    select_session_id: Some(_),
                    ..
                }
            )),
            "PromoteQaToAgent must open the AI window with the promoted session_id"
        );
        let list_sess = core.handle_ui_message(UiToHost::AgentRpc {
            request_id: "r-sess".to_string(),
            payload_json: serde_json::json!({ "op": "list_sessions" }).to_string(),
        });
        assert!(list_sess.iter().any(|e| matches!(
            e,
            HostEffect::SendToAgent(HostToUi::AgentRpcReply {
                request_id,
                result_json: Some(raw),
                error: None
            }) if request_id == "r-sess" && raw.contains("Summarize project structure")
        )));

        // 6. AgentSetApprovalPolicy, AgentSetThinkingLevel, and AgentSelectModel persist and surface in AgentInitState.
        let _ = core.handle_ui_message(UiToHost::AgentSetApprovalPolicy {
            policy: "auto_all".to_string(),
        });
        let _ = core.handle_ui_message(UiToHost::AgentSetThinkingLevel {
            level: "off".to_string(),
        });
        let _ = core.handle_ui_message(UiToHost::AgentSelectModel {
            provider_id: Some("claude-local".to_string()),
            model_override: Some("claude-opus".to_string()),
        });
        assert_eq!(core.settings.agent_approval_policy, "auto_all");
        assert_eq!(core.settings.agent_thinking_level, "off");
        assert_eq!(core.active_agent_provider().unwrap().model, "claude-opus");
        let ready_effs = core.handle_ui_message(UiToHost::AgentWindowReady);
        assert!(ready_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToAgent(HostToUi::AgentInitState {
                approval_policy,
                thinking_level,
                selected_provider_id,
                selected_model_override,
                ..
            }) if approval_policy == "auto_all"
                && thinking_level == "off"
                && selected_provider_id.as_deref() == Some("claude-local")
                && selected_model_override.as_deref() == Some("claude-opus")
        )));

        core.shutdown_agent_runtime();
    }
}
