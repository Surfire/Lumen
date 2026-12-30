//! Native Win32 + WebView2 desktop launcher shell, decomposed into cohesive submodules:
//! - [`state`]: `HostCore` state container, panel sizing, snapshots, and virtual icon URLs.
//! - [`dispatch`]: `UiToHost` message routing and Agent window coordination.
//! - [`handlers`]: Search, preview, script, Gemma, updater, and settings mutation handlers.
//! - [`runtime`] (`#[cfg(windows)]`): Win32 message loop, shared `ICoreWebView2Environment`, and idle suspension.
//! - [`workers`] (`#[cfg(windows)]`): Background search, preview, AI streaming, and download workers.
//! - [`smoke`]: `--smoke` self-verification suite.

mod dispatch;
mod handlers;
#[cfg(windows)]
mod runtime;
mod smoke;
mod state;
#[cfg(test)]
mod tests;
#[cfg(windows)]
mod workers;

#[cfg(windows)]
pub(crate) use runtime::{
    apply_suggested_rect, cursor_monitor_dpi, fit_current_window, window_monitor_info_and_dpi,
};
pub use state::HostCore;

#[allow(unused_imports)]
use crate::actions::{
    ActionOutcome, activate_result_localized, build_clipboard_sort_menu_entry_for_locale,
    build_clipboard_sort_submenu_for_locale, build_context_actions_for_locale_with_context,
    build_context_actions_for_locale_with_pin, build_file_sort_menu_entry_for_locale,
    build_file_sort_submenu_for_locale, build_open_in_ai_submenu_for_locale,
    execute_action_localized, extract_copy_name, format_copied_toast,
};
use crate::apps::AppCatalog;
use crate::bookmarks::BookmarkLibrary;
use crate::browser_tabs::{
    BrowserTabCache, BrowserTabProvider, BrowserTabTarget, default_browser_tab_provider,
    format_tab_markdown_or_title,
};
use crate::clipboard::{
    ClipboardHistoryItem, ClipboardHistoryStore, ClipboardTracker, MAX_IMAGE_PNG_BYTES,
    clipboard_image_mime_for_path,
};
use crate::currency::CurrencyRateStore;
use crate::engine::{EmbeddingRuntimeConfig, EngineHandle};
use crate::frecency::FrecencyStore;
use crate::gemma_runtime::{
    GemmaHomeStatus, GemmaUninstallReport, GemmaUninstallTarget, HardwareCapability,
    OfflineGemmaImportKind, Sha256, detect_hardware_capability, inspect_gemma_home,
};
use crate::hotkey::{
    HotKeyConfig, HotKeyStatus, parse_tiling_hotkey_action,
    probe_external_keybinding_conflicts_with_extra,
};
#[cfg(windows)]
use crate::hotkey::{tiling_action_from_hotkey_id, tiling_hotkey_id};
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
    UpdateStatusView, VolumeScanTelemetryView,
};
use crate::quick_switch::{
    DialogAdapter, DialogContext, DialogKind, SwitchOutcome, open_explorer_folders,
};
use crate::scripts::{ScriptCatalog, ScriptEntry, ScriptMode};
#[cfg(windows)]
use crate::search::diagnose_search_state;
use crate::search::{
    QueryState, SearchEvalOptions, SearchServices, disambiguate_file_subtitles, evaluate_search,
    evaluate_search_with_diagnostics, frecency_key_for_row, resolve_translation_target_lang,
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
use crate::translation::{stream_prompt, validate_endpoint_syntax_with_policy};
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
use std::collections::HashSet;
use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

const RELEASES_PAGE_URL: &str = "https://github.com/Surfire/Lumen/releases";

pub(super) fn cached_hardware_capability() -> &'static HardwareCapability {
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
        return smoke::run_smoke(onedrive_sample.as_deref());
    }

    #[cfg(windows)]
    {
        runtime::run_desktop_shell(start_hidden)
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
        diagnostic: Option<crate::protocol::SearchDiagnostic>,
    },
}

/// Latest indexed-name lookup, coalesced independently of launcher searches.
#[derive(Clone, Debug)]
pub struct AgentFileSearch {
    request_id: u64,
    query: String,
    limit: usize,
}

/// One existing clipboard image queued for silent background OCR backfill.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardBackfillOcrItem {
    pub id: String,
    pub image_path: PathBuf,
}

/// Incremental background backfill plan for existing clipboard history (newest-first).
#[derive(Clone, Debug)]
pub struct ClipboardBackfillPlan {
    pub vectors_db: PathBuf,
    pub ocr_items: Vec<ClipboardBackfillOcrItem>,
    pub text_items: Vec<lumen::clipboard_index::ClipboardTextInput>,
    pub image_items: Vec<lumen::clipboard_index::ClipboardImageInput>,
    pub cancel: Arc<AtomicBool>,
}

/// Progress notification posted by the background clipboard backfill worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipboardBackfillProgress {
    pub indexed: usize,
    pub total: usize,
    pub done: bool,
}

/// Side-effect commands produced by pure `HostCore` state transitions for the native shell.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug)]
pub enum HostEffect {
    SendToUi(HostToUi),
    SendToSettings(HostToUi),
    PushSelectionUpdate(usize),
    ResizePanel,
    ShowPanel,
    HidePanel,
    ShowFloatingPreview(PreviewUiState),
    HideFloatingPreview,
    RebindHotKey(HotKeyConfig),
    RebindClipboardHotKey(Option<HotKeyConfig>),
    RebindTilingHotKey {
        action: lumen_domain::window_layout::TilingHotkeyAction,
        config: Option<HotKeyConfig>,
    },
    ArmClipboardExpiryTimer(Option<u64>),
    SetHotKeyRecording(bool),
    SetPanelKeybindingRecording(bool),
    SyncQuickLookHook(bool),
    WalkFaytFolder {
        generation: u64,
        folder: PathBuf,
        cancel: Arc<AtomicBool>,
    },
    LocateInExplorer {
        origin: crate::explorer_fayt::ExplorerFaytOrigin,
        path: String,
    },
    PerformShellAction {
        action_id: String,
        path: String,
    },
    EmptyRecycleBin,
    OpenSettingsWindow(Option<String>),
    OpenAgentWindow {
        select_session_id: Option<String>,
        initial_prompt: Option<String>,
        draft_prompt: Option<String>,
        attached_files: Vec<String>,
    },
    SendToAgent(HostToUi),
    SearchAgentFiles(AgentFileSearch),
    StartAgentWorkspaceRun {
        request_id: u64,
        session_id: Option<String>,
        prompt: String,
        workspace_dir: Option<String>,
        active_skill: Option<String>,
        attached_files: Vec<String>,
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
        file_sort: lumen_domain::SearchSort,
        lane1_rows: Vec<ResultRow>,
        settings: Arc<WinSettings>,
        captured_context: Option<Arc<CapturedContext>>,
        locale: String,
        frecency: Arc<FrecencyStore>,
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
    RetryColdSelectionForAiPrompt {
        generation: u64,
        foreground_hwnd: isize,
        mode: String,
        text: String,
        target_lang: Option<String>,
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
        clip_ids: Vec<String>,
        text: String,
        target_hwnd: isize,
    },
    PasteMixed {
        clips: Vec<ClipboardHistoryItem>,
        target_hwnd: isize,
        reopen: bool,
    },
    PasteAndReturn {
        clip_ids: Vec<String>,
        item: ClipboardHistoryItem,
        target_hwnd: isize,
    },
    PasteClipboardItem {
        clip_ids: Vec<String>,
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
    PickDiagnosticsExport,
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
    DeleteGemmaAssets {
        target: GemmaUninstallTarget,
        gemma_home: PathBuf,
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
    ApplyPortableUpdate {
        zip_path: PathBuf,
        install_dir: PathBuf,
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
    StartFilesDrag {
        paths: Vec<PathBuf>,
    },
    RunClipboardOcr {
        clip_id: String,
        image_path: PathBuf,
    },
    RunBackgroundClipboardOcr {
        clip_id: String,
        image_path: PathBuf,
    },
    ScheduleClipboardEnrichedSearch {
        generation: u64,
        vectors_db: PathBuf,
        request: lumen::clipboard_index::ClipboardEnrichedRequest,
    },
    ScheduleClipboardBackfill(ClipboardBackfillPlan),
    IndexClipboardTexts {
        vectors_db: PathBuf,
        items: Vec<lumen::clipboard_index::ClipboardTextInput>,
    },
    IndexClipboardImages {
        vectors_db: PathBuf,
        items: Vec<lumen::clipboard_index::ClipboardImageInput>,
    },
    ExecuteBrowserTabAction {
        action: String,
        target: BrowserTabTarget,
    },
}

#[cfg_attr(not(windows), allow(dead_code))]
#[cfg(test)]
pub(super) fn settings_window_title(is_zh: bool) -> &'static str {
    if is_zh {
        "Lumen 偏好设置"
    } else {
        "Lumen Settings"
    }
}

#[cfg(windows)]
pub(super) fn settings_window_title_for_locale(locale: &str) -> &'static str {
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
pub(super) fn parse_win32_filter_specs(filter: &str) -> Vec<(String, String)> {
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

pub(super) fn mft_volume_to_view(vol: &NtfsVolumeInfo) -> MftVolumeView {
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
        usn_journal_readable: vol.usn_journal_readable,
        access_state: access_state.to_string(),
        fallback_reason: vol.fallback_reason.clone(),
        is_external: vol.is_external,
    }
}

pub(super) fn volume_telemetry_to_view(
    t: &lumen::VolumeInitialScanTelemetry,
) -> VolumeScanTelemetryView {
    VolumeScanTelemetryView {
        drive: t.drive.clone(),
        requested_engine: t.requested_engine.clone(),
        effective_engine: t.effective_engine.clone(),
        fallback_reason: t.fallback_reason.clone(),
        phase: t.phase.clone(),
        elapsed_ms: t.elapsed_ms,
        enumerated: t.enumerated,
        indexed: t.indexed,
        skipped: t.skipped,
        unreadable: t.unreadable,
        peak_working_set_bytes: t.peak_working_set_bytes,
        baseline_usn: t.baseline_usn,
        committed_usn: t.committed_usn,
        replayed_changes: t.replayed_changes,
        full_scan_count: t.full_scan_count,
        recovery_reason: t.recovery_reason.clone(),
    }
}

pub(super) fn ai_provider_secret_key(provider_id: &str) -> String {
    format!("ai-provider:{provider_id}")
}

pub(super) fn clipboard_command_tail(raw: &str) -> Option<&str> {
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

pub(super) fn strip_clipboard_query_sort_tokens(
    query: &str,
    direct_clipboard_mode: bool,
) -> (String, bool) {
    if direct_clipboard_mode {
        return crate::search::strip_inline_sort_tokens(query);
    }
    let trimmed = query.trim();
    let lower = trimmed.to_lowercase();
    for prefix in ["cb", "clip", "剪贴板"] {
        if lower.starts_with(prefix) {
            let after = &trimmed[prefix.len()..];
            if after.chars().next().is_some_and(char::is_whitespace) {
                let raw_prefix = &trimmed[..prefix.len()];
                let (cleaned_tail, changed) = crate::search::strip_inline_sort_tokens(after.trim());
                if !changed {
                    return (query.to_string(), false);
                }
                if cleaned_tail.is_empty() {
                    return (format!("{raw_prefix} "), true);
                }
                return (format!("{raw_prefix} {cleaned_tail}"), true);
            }
        }
    }
    (query.to_string(), false)
}

pub(super) fn extract_script_argument(query: &str, entry: &ScriptEntry) -> Option<String> {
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

pub(super) fn read_safe_clipboard_for_snippet() -> Option<String> {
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

pub(super) fn initial_clipboard_seq() -> u32 {
    #[cfg(windows)]
    {
        unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() }
    }
    #[cfg(not(windows))]
    {
        0
    }
}

pub(super) fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(super) fn normalize_cmp_path(path: &str) -> String {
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
        "window:swap" => Some(WindowCommand::Swap),
        "window:rotate" => Some(WindowCommand::Rotate),
        "window:rotate-ccw" => Some(WindowCommand::RotateCcw),
        "window:top-third" => Some(WindowCommand::TopThird),
        "window:middle-third" => Some(WindowCommand::MiddleThird),
        "window:bottom-third" => Some(WindowCommand::BottomThird),
        "window:top-two-thirds" => Some(WindowCommand::TopTwoThirds),
        "window:bottom-two-thirds" => Some(WindowCommand::BottomTwoThirds),
        other => {
            let suffix = other.strip_prefix("window:auto-tile-")?;
            let weights: Vec<u32> = suffix
                .split('-')
                .map(|part| part.parse::<u32>().ok())
                .collect::<Option<Vec<_>>>()?;
            WindowSplitRatio::new(weights).map(WindowCommand::AutoTileRatio)
        }
    }
}

pub(super) fn toast_info(message: impl Into<String>) -> HostEffect {
    HostEffect::SendToUi(HostToUi::Toast {
        message: message.into(),
        is_error: false,
    })
}

pub(super) fn toast_error(message: impl Into<String>) -> HostEffect {
    HostEffect::SendToUi(HostToUi::Toast {
        message: message.into(),
        is_error: true,
    })
}

#[cfg(any(windows, test))]
pub(super) fn build_tray_menu_state(
    zh: bool,
    index_status: &crate::protocol::IndexStatusView,
    update_status: &UpdateStatusView,
) -> crate::tray::TrayMenuState {
    let status_line = if !index_status.file_indexing_enabled {
        if zh {
            "文件索引已关闭".to_string()
        } else {
            "File indexing off".to_string()
        }
    } else if index_status.indexing_paused {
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

/// Grace window after showing the launcher during which spurious, non-click
/// `WM_ACTIVATE(WA_INACTIVE)` notifications (e.g. `AttachThreadInput` detach,
/// IME transitions, or lone-Ctrl listeners reacting to forwarded `Ctrl UP`)
/// are ignored so the panel never flash-hides on wake.
#[cfg(any(windows, test))]
pub(super) const INACTIVE_HIDE_GRACE_MS: u64 = 180;

/// Inputs evaluated when deciding whether `WM_ACTIVATE(WA_INACTIVE)` on the
/// main launcher window should dismiss the panel.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct InactiveHideInput {
    pub acquiring_foreground: bool,
    pub last_shown_at: Option<std::time::Instant>,
    pub now: std::time::Instant,
    pub other_is_null: bool,
    pub other_is_family: bool,
    pub fg_is_family: bool,
    pub pointer_button_down: bool,
    pub ime_composing: bool,
    pub returning_to_history: bool,
    pub dragging_panel: bool,
    pub dragging_file: bool,
}

/// Pure policy deciding whether `WM_ACTIVATE(WA_INACTIVE)` should hide the launcher.
/// Explicit dismissal (`Esc`, `ClosePanel`, repeated global hotkey toggle) always
/// bypasses this helper and calls `hide_panel()` directly.
#[cfg(any(windows, test))]
pub(super) fn should_hide_on_inactive(input: InactiveHideInput) -> bool {
    if input.acquiring_foreground
        || input.ime_composing
        || input.returning_to_history
        || input.dragging_panel
        || input.dragging_file
        || input.other_is_family
    {
        return false;
    }

    let in_grace = input.last_shown_at.is_some_and(|shown_at| {
        input.now.saturating_duration_since(shown_at)
            < std::time::Duration::from_millis(INACTIVE_HIDE_GRACE_MS)
    });
    !(in_grace && (input.other_is_null || input.fg_is_family || !input.pointer_button_down))
}

/// Maximum session MRU directories retained for Open/Save Quick Switch.
pub(super) const MAX_QUICK_SWITCH_MRU: usize = 8;
/// Maximum total deduplicated candidate folders displayed in Quick Switch.
pub(super) const MAX_QUICK_SWITCH_CANDIDATES: usize = 12;

/// Unified lightweight floating preview session state owned by [`HostCore`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PreviewSession {
    pub from_explorer: bool,
    pub owner_hwnd: isize,
    pub snapshot_paths: Vec<String>,
    pub snapshot_index: usize,
    pub generation: u64,
}

impl PreviewSession {
    pub fn reset(&mut self) {
        self.from_explorer = false;
        self.owner_hwnd = 0;
        self.snapshot_paths.clear();
        self.snapshot_index = 0;
        self.generation = 0;
    }

    pub fn current_path(&self) -> Option<&str> {
        self.snapshot_paths
            .get(self.snapshot_index)
            .map(String::as_str)
    }

    pub fn navigate(&mut self, delta: i32) -> Option<String> {
        if self.snapshot_paths.len() <= 1 || delta == 0 {
            return None;
        }
        let max_idx = (self.snapshot_paths.len() - 1) as isize;
        let next = (self.snapshot_index as isize + delta as isize).clamp(0, max_idx) as usize;
        if next == self.snapshot_index {
            return None;
        }
        self.snapshot_index = next;
        self.snapshot_paths.get(next).cloned()
    }
}

#[cfg(test)]
pub(super) fn merge_quick_switch_folders(
    pinned: &[QuickSwitchFolder],
    explorer: Vec<QuickSwitchFolder>,
) -> Vec<QuickSwitchFolder> {
    merge_quick_switch_folders_with_mru(pinned, explorer, &[], None)
}

/// Merges Quick Switch folder candidates in strict priority order:
/// pinned → open Explorer windows → session MRU (≤8) → safe fresh clipboard directory,
/// deduplicating case-insensitively and capping total output to 12 entries.
pub(super) fn merge_quick_switch_folders_with_mru(
    pinned: &[QuickSwitchFolder],
    explorer: Vec<QuickSwitchFolder>,
    mru: &[QuickSwitchFolder],
    clipboard_dir: Option<&QuickSwitchFolder>,
) -> Vec<QuickSwitchFolder> {
    let mut seen = HashSet::new();
    let mut merged = Vec::with_capacity(MAX_QUICK_SWITCH_CANDIDATES);
    for folder in pinned
        .iter()
        .cloned()
        .chain(explorer)
        .chain(mru.iter().take(MAX_QUICK_SWITCH_MRU).cloned())
        .chain(clipboard_dir.cloned())
    {
        if merged.len() >= MAX_QUICK_SWITCH_CANDIDATES {
            break;
        }
        let key = quick_switch_dedupe_key(&folder.path);
        if !key.is_empty() && seen.insert(key) {
            merged.push(folder);
        }
    }
    merged
}

/// Validates a fresh clipboard text string as a local, non-symlink, non-cloud-placeholder directory
/// candidate for Quick Switch without writing to or altering the clipboard.
pub(super) fn safe_clipboard_folder_candidate(raw: &str) -> Option<QuickSwitchFolder> {
    let trimmed = raw.trim().trim_matches('"').trim_matches('\'').trim();
    if trimmed.is_empty() || trimmed.len() > 260 || trimmed.contains(['\n', '\r', '\0']) {
        return None;
    }
    let path = Path::new(trimmed);
    if !path.is_absolute() {
        return None;
    }
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return None;
    }
    if is_path_cloud_placeholder_or_disallowed(path) {
        return None;
    }
    let normalized = trimmed.trim_end_matches(['\\', '/']).to_string();
    let display_path = if normalized.len() == 2 && normalized.as_bytes()[1] == b':' {
        format!("{normalized}\\")
    } else if normalized.is_empty() {
        trimmed.to_string()
    } else {
        normalized
    };
    Some(QuickSwitchFolder {
        name: folder_display_name(&display_path),
        path: display_path,
        pinned: false,
    })
}

pub(super) fn quick_switch_dedupe_key(path: &str) -> String {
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

pub(super) fn folder_display_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| path.to_string())
}

pub(super) fn row_is_directory(row: &ResultRow, path: &str) -> bool {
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

/// Computes `(x, y, width, height)` in physical pixels inside `work_area` `(left, top, right, bottom)`,
/// clamping logical dimensions via `lumen_domain::panel_layout::clamp_to_work_area` so 125%–200%
/// Windows HiDPI laptops never clip empty-state hints or inline previews (`#175`).
pub fn compute_panel_window_rect(
    work_area: (i32, i32, i32, i32),
    logical_size: (i32, i32),
    dpi: u32,
) -> (i32, i32, i32, i32) {
    let (left, top, right, bottom) = work_area;
    let avail_w = (right - left).max(1);
    let avail_h = (bottom - top).max(1);

    let effective_dpi = dpi.max(96) as i64;
    let work_w_dip = ((i64::from(avail_w) * 96) / effective_dpi) as i32;
    let work_h_dip = ((i64::from(avail_h) * 96) / effective_dpi) as i32;
    let (clamped_w, clamped_h) = lumen_domain::panel_layout::clamp_to_work_area(
        logical_size.0,
        logical_size.1,
        work_w_dip,
        work_h_dip,
    );

    let phys_w = scale_logical_px(clamped_w, dpi).min(avail_w);
    let phys_h = scale_logical_px(clamped_h, dpi).min(avail_h);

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
    let Some((left, top, width)) = current_rect else {
        return compute_panel_window_rect(work_area, logical_size, dpi);
    };
    let (_, _, new_width, _) = compute_panel_window_rect(work_area, logical_size, dpi);
    let center = left + width.max(1) / 2;
    compute_restored_panel_rect(
        work_area,
        Some((center - new_width / 2, top)),
        logical_size,
        dpi,
    )
}

/// Formats the `HKCU\...\Run\Lumen` command line so Windows sign-in starts Lumen silently in tray.
pub fn format_launch_at_login_command(exe: &Path) -> String {
    format!("\"{}\" --background", exe.display())
}

/// Enables or disables launching Lumen silently (`--background`) at Windows sign-in (`HKCU\...\Run\Lumen`).
pub(super) fn set_launch_at_login_background(enabled: bool) -> Result<()> {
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

/// Returns whether a Win32 host window should enable translucent DWM backdrop composition.
/// Dense reading surfaces (Settings / Agent) pass `wants_backdrop = false` so WebView2 stays
/// opaque (`A = 255`) and DirectWrite ClearType subpixel antialiasing remains active even when
/// Windows Transparency Effects are enabled.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn should_enable_dwm_backdrop(transparency_enabled: bool, wants_backdrop: bool) -> bool {
    wants_backdrop && transparency_enabled
}

/// Builds the startup clipboard backfill effect while dropping the `RefCell<HostCore>` mutable
/// borrow before returning, so downstream `execute_effects` -> `spawn_clipboard_backfill` can
/// safely call `core.borrow()` without panicking (`RefCell already mutably borrowed`).
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn take_startup_clipboard_backfill(
    core: &std::cell::RefCell<HostCore>,
) -> Option<HostEffect> {
    core.borrow_mut().build_schedule_clipboard_backfill_effect()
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

    if should_enable_dwm_backdrop(is_transparency_enabled(), backdrop != DWMSBT_NONE) {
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
