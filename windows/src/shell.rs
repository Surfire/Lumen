//! Win32 panel window lifecycle, DPI positioning, and host message loop.

use crate::actions::{ActionOutcome, activate_result, build_context_actions, execute_action};
use crate::apps::AppCatalog;
use crate::engine::EngineHandle;
use crate::hotkey::{HotKeyConfig, HotKeyStatus};
use crate::preview::{
    PreviewOutcome, PreviewResourceRegistry, is_allowed_webview_url, preview_xlsx_via_ffi,
    render_preview,
};
use crate::protocol::{
    ContextActionItem, FileDialogBanner, HostToUi, OverlayState, PanelGeometry, PreviewPayload,
    PreviewUiState, QuickSwitchFolder, ResultKind, ResultRow, ScopeBreadcrumb, UiToHost,
};
use crate::quick_switch::{
    DialogAdapter, DialogContext, DialogKind, SwitchOutcome, execute_quick_switch,
    open_explorer_folders,
};
use crate::search::{QueryState, evaluate_search};
use crate::settings::WinSettings;
use crate::webview::{PREVIEW_ORIGIN, UI_ORIGIN, resolve_virtual_request};
use anyhow::{Context, Result};
use serde::Serialize;
use std::collections::HashSet;
use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

/// Runs the interactive Windows launcher message loop or `--smoke` self-check.
pub fn run(smoke: bool) -> Result<()> {
    run_with_options(smoke, None)
}

/// Runs the launcher host or `--smoke` self-check with optional CLI parameters.
pub fn run_with_options(smoke: bool, onedrive_sample: Option<PathBuf>) -> Result<()> {
    if smoke {
        return run_smoke(onedrive_sample.as_deref());
    }

    #[cfg(windows)]
    {
        windows_host::run_desktop_shell()
    }

    #[cfg(not(windows))]
    {
        let _ = onedrive_sample;
        anyhow::bail!("lumen-win desktop shell is only supported on Windows")
    }
}

/// Side-effect commands produced by pure `HostCore` state transitions for the native shell.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostEffect {
    SendToUi(HostToUi),
    ResizePanel,
    HidePanel,
    ShowFloatingPreview(PreviewPayload),
    HideFloatingPreview,
    RebindHotKey(HotKeyConfig),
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
    apps: AppCatalog,
    settings: WinSettings,
    settings_path: PathBuf,
    dialog_adapter: Box<dyn DialogAdapter>,
    preview_registry: Arc<Mutex<PreviewResourceRegistry>>,
    query: String,
    scope_stack: Vec<ScopeBreadcrumb>,
    mode: Option<String>,
    results: Vec<ResultRow>,
    selected_index: usize,
    overlay: OverlayState,
    context_items: Vec<ContextActionItem>,
    preview_state: PreviewUiState,
    preview_sheet_index: usize,
    floating_preview_open: bool,
    ime_composing: bool,
    hotkey_status: HotKeyStatus,
    dark_mode: bool,
    locale: String,
    active_dialog: Option<DialogContext>,
    quick_switch_folders: Vec<QuickSwitchFolder>,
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
        let hotkey_status = HotKeyStatus {
            active: false,
            shortcut: settings.hotkey.format_shortcut(),
            conflict: None,
        };
        let mut core = Self {
            engine,
            apps,
            settings,
            settings_path,
            dialog_adapter,
            preview_registry: Arc::new(Mutex::new(PreviewResourceRegistry::new())),
            query: String::new(),
            scope_stack: Vec::new(),
            mode: None,
            results: Vec::new(),
            selected_index: 0,
            overlay: OverlayState::None,
            context_items: Vec::new(),
            preview_state: PreviewUiState::Hidden,
            preview_sheet_index: 0,
            floating_preview_open: false,
            ime_composing: false,
            hotkey_status,
            dark_mode,
            locale,
            active_dialog: None,
            quick_switch_folders: Vec::new(),
        };
        core.refresh_results();
        core
    }

    pub fn preview_registry(&self) -> Arc<Mutex<PreviewResourceRegistry>> {
        Arc::clone(&self.preview_registry)
    }

    pub fn engine(&self) -> &EngineHandle {
        &self.engine
    }

    pub fn hotkey_config(&self) -> HotKeyConfig {
        self.settings.hotkey
    }

    pub fn set_hotkey_status(&mut self, status: HotKeyStatus) {
        self.hotkey_status = status;
    }

    pub fn set_dark_mode(&mut self, dark_mode: bool) {
        self.dark_mode = dark_mode;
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

    pub fn refresh_apps(&mut self, apps: AppCatalog) {
        self.apps = apps;
        self.refresh_results();
    }

    /// Probes active native Open/Save dialog before showing the launcher panel.
    pub fn prepare_for_show(&mut self) -> Vec<HostEffect> {
        self.active_dialog = self.dialog_adapter.active_dialog();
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
    pub fn current_logical_size(&self) -> (i32, i32) {
        let has_banner = self.file_dialog_banner().is_some();
        let empty_query = self.query.trim().is_empty() && self.scope_stack.is_empty();
        PanelGeometry::compute_size(&self.results, &self.overlay, has_banner, empty_query)
    }

    pub fn state_update_message(&self) -> HostToUi {
        let panel_mode = if self.active_dialog.is_some() {
            "quick_switch"
        } else {
            "search"
        };
        HostToUi::StateUpdate {
            query: self.query.clone(),
            scope_stack: self.scope_stack.clone(),
            results: self.results.clone(),
            selected_index: self.selected_index,
            panel_mode: panel_mode.to_string(),
            overlay: self.overlay.clone(),
            file_dialog_banner: self.file_dialog_banner(),
            quick_switch_folders: self.quick_switch_folders.clone(),
            hotkey_status: crate::protocol::HotKeyStatusView::from(&self.hotkey_status),
            default_file_action: self.settings.default_file_action,
            dark_mode: self.dark_mode,
            locale: self.locale.clone(),
            index_status: self.engine.status(),
            captured_context: None,
            pinned_snippets: Vec::new(),
            theme_mode: if self.dark_mode {
                "dark".to_string()
            } else {
                "system".to_string()
            },
        }
    }

    fn state_update_effect(&self) -> HostEffect {
        HostEffect::SendToUi(self.state_update_message())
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
            UiToHost::RunContextAction { action_id, path } => {
                self.handle_run_context_action(action_id, path)
            }
            UiToHost::PushFolderScope { path, name } => self.handle_push_folder_scope(path, name),
            UiToHost::PopFolderScope => self.handle_pop_folder_scope(),
            UiToHost::ToggleInlinePreview => self.handle_toggle_inline_preview(),
            UiToHost::OpenFloatingPreview => self.handle_open_floating_preview(),
            UiToHost::CloseFloatingPreview => {
                self.floating_preview_open = false;
                vec![HostEffect::HideFloatingPreview]
            }
            UiToHost::ClosePanel => {
                self.dismiss_transient_state();
                vec![HostEffect::HideFloatingPreview, HostEffect::HidePanel]
            }
            UiToHost::QuickSwitchSelect { path, is_dir } => {
                if let Some(dialog) = self.active_dialog.clone() {
                    self.execute_quick_switch_target(dialog, &path, is_dir)
                } else {
                    vec![toast_error("No active file dialog")]
                }
            }
            UiToHost::QuickSwitchDismiss => {
                self.active_dialog = None;
                self.quick_switch_folders.clear();
                self.refresh_results();
                vec![self.state_update_effect(), HostEffect::ResizePanel]
            }
            UiToHost::SetDefaultFileAction { action } => {
                self.settings.default_file_action = action;
                let mut effects = self.persist_settings();
                effects.push(self.state_update_effect());
                effects.push(toast_info("Updated default file action"));
                effects
            }
            UiToHost::SetFolderAlias { alias, path } => {
                let normalized = alias.trim().to_ascii_lowercase();
                if normalized.is_empty() || normalized.chars().any(char::is_whitespace) {
                    return vec![toast_error(
                        "Folder alias cannot be empty or contain spaces",
                    )];
                }
                self.settings
                    .folder_aliases
                    .insert(normalized.clone(), PathBuf::from(path));
                let mut effects = self.persist_settings();
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(toast_info(format!("Saved folder alias '{normalized}'")));
                effects
            }
            UiToHost::RemoveFolderAlias { alias } => {
                let normalized = alias.trim().to_ascii_lowercase();
                self.settings.folder_aliases.remove(&normalized);
                let mut effects = self.persist_settings();
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(toast_info(format!("Removed folder alias '{normalized}'")));
                effects
            }
            UiToHost::SetHotKey { modifiers, vk } => {
                self.settings.hotkey = HotKeyConfig { modifiers, vk };
                let mut effects = self.persist_settings();
                effects.push(HostEffect::RebindHotKey(self.settings.hotkey));
                effects
            }
            UiToHost::ImeComposition { active } => {
                self.ime_composing = active;
                Vec::new()
            }
            UiToHost::PreviewSheetSelect { index } => self.handle_preview_sheet_select(index),
            UiToHost::HydrateAndPreview { .. }
            | UiToHost::CancelPreviewHydration
            | UiToHost::OpenSettings { .. }
            | UiToHost::RequestSettingsSnapshot
            | UiToHost::StripCapturedContext
            | UiToHost::SetThemeMode { .. }
            | UiToHost::SetLocale { .. }
            | UiToHost::SetLaunchAtLogin { .. }
            | UiToHost::SetClipboardConfig { .. }
            | UiToHost::ClipboardAction { .. }
            | UiToHost::SetSelectionEnabled { .. }
            | UiToHost::SetBookmarksEnabled { .. }
            | UiToHost::SetCurrencyAutoRefresh { .. }
            | UiToHost::RefreshCurrencyRates
            | UiToHost::SaveSnippet { .. }
            | UiToHost::DeleteSnippet { .. }
            | UiToHost::ToggleSnippetPin { .. }
            | UiToHost::PickFolderFor { .. }
            | UiToHost::PickFileForDiagnosis
            | UiToHost::ApplyIndexScope { .. }
            | UiToHost::TriggerReindex
            | UiToHost::VolumeAction { .. }
            | UiToHost::RemoveQuickSwitchPin { .. }
            | UiToHost::AddQuickSwitchPin { .. }
            | UiToHost::SaveAiProvider { .. }
            | UiToHost::DeleteAiProvider { .. }
            | UiToHost::SetTranslationTargetLang { .. }
            | UiToHost::TestAiProvider { .. }
            | UiToHost::FetchAiModels { .. }
            | UiToHost::RunAiPrompt { .. }
            | UiToHost::CancelAiPrompt
            | UiToHost::ApplyAiResult { .. }
            | UiToHost::SetScriptsConfig { .. }
            | UiToHost::RefreshScripts
            | UiToHost::OpenDataDir => Vec::new(),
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
        let mut effects = Vec::new();
        if matches!(self.overlay, OverlayState::ContextMenu { .. }) {
            self.overlay = OverlayState::None;
            self.context_items.clear();
            effects.push(HostEffect::SendToUi(HostToUi::ContextMenuUpdate {
                open: false,
                items: Vec::new(),
            }));
        }
        self.refresh_results();
        self.selected_index = 0;

        if matches!(self.overlay, OverlayState::InlinePreview { .. }) {
            effects.extend(self.refresh_inline_preview_for_selection());
        }
        effects.push(self.state_update_effect());
        effects.push(HostEffect::ResizePanel);
        effects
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
        }
        effects.push(self.state_update_effect());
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
            return self.execute_quick_switch_target(dialog, path_str, is_dir);
        }

        if row.kind == ResultKind::QuickSwitchFolder
            && !alternate
            && let Some(path_str) = row.path.as_deref()
        {
            return self.handle_push_folder_scope(path_str.to_string(), row.title);
        }

        let outcome = activate_result(&row, self.settings.default_file_action, alternate);
        self.apply_action_outcome(outcome)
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

        let Some(row) = self.results.get(self.selected_index).cloned() else {
            return Vec::new();
        };
        let items = build_context_actions(&row, self.settings.default_file_action);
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
        self.overlay = OverlayState::None;
        self.context_items.clear();
        let mut effects = vec![HostEffect::SendToUi(HostToUi::ContextMenuUpdate {
            open: false,
            items: Vec::new(),
        })];

        if action_id == "preview" {
            effects.extend(self.open_inline_preview_for_path(path));
            effects.push(self.state_update_effect());
            effects.push(HostEffect::ResizePanel);
            return effects;
        }
        if action_id == "scope_into" {
            let name = folder_display_name(&path);
            effects.extend(self.handle_push_folder_scope(path, name));
            return effects;
        }

        effects.extend(self.dispatch_action(&action_id, &path));
        effects.push(self.state_update_effect());
        effects.push(HostEffect::ResizePanel);
        effects
    }

    fn handle_push_folder_scope(&mut self, path: String, name: String) -> Vec<HostEffect> {
        if self.scope_stack.last().map(|s| &s.path) != Some(&path) {
            self.scope_stack.push(ScopeBreadcrumb { path, name });
        }
        self.query.clear();
        self.selected_index = 0;
        self.overlay = OverlayState::None;
        self.context_items.clear();
        self.preview_state = PreviewUiState::Hidden;
        self.refresh_results();
        vec![
            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state: PreviewUiState::Hidden,
            }),
            self.state_update_effect(),
            HostEffect::ResizePanel,
        ]
    }

    fn handle_pop_folder_scope(&mut self) -> Vec<HostEffect> {
        if self.scope_stack.pop().is_none() {
            return Vec::new();
        }
        self.selected_index = 0;
        self.refresh_results();
        vec![self.state_update_effect(), HostEffect::ResizePanel]
    }

    fn handle_toggle_inline_preview(&mut self) -> Vec<HostEffect> {
        if matches!(self.overlay, OverlayState::InlinePreview { .. }) {
            self.overlay = OverlayState::None;
            self.preview_state = PreviewUiState::Hidden;
            return vec![
                HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                    state: PreviewUiState::Hidden,
                }),
                self.state_update_effect(),
                HostEffect::ResizePanel,
            ];
        }

        let Some(path) = self.selected_preview_path() else {
            return Vec::new();
        };
        self.preview_sheet_index = 0;
        let mut effects = self.open_inline_preview_for_path(path);
        effects.push(self.state_update_effect());
        effects.push(HostEffect::ResizePanel);
        effects
    }

    fn handle_open_floating_preview(&mut self) -> Vec<HostEffect> {
        let Some(path) = self.active_or_selected_preview_path() else {
            return Vec::new();
        };
        let outcome = self.render_preview_outcome(Path::new(&path), self.preview_sheet_index);
        match outcome {
            PreviewOutcome::Ready(payload) => {
                self.floating_preview_open = true;
                vec![HostEffect::ShowFloatingPreview(payload)]
            }
            PreviewOutcome::Placeholder {
                name,
                path,
                provider,
            } => {
                let state = PreviewUiState::Placeholder {
                    name: name.clone(),
                    path,
                    provider: provider.clone(),
                };
                self.preview_state = state.clone();
                vec![
                    HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                    toast_info(format!("{name} ({provider}) is cloud-only")),
                ]
            }
            PreviewOutcome::Unavailable { reason, .. } => vec![toast_error(reason)],
        }
    }

    fn handle_preview_sheet_select(&mut self, index: usize) -> Vec<HostEffect> {
        self.preview_sheet_index = index;
        let Some(path) = self.active_or_selected_preview_path() else {
            return Vec::new();
        };
        let state = self.render_preview_ui_state(Path::new(&path), index);
        self.preview_state = state.clone();
        let mut effects = vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
            state: state.clone(),
        })];
        if self.floating_preview_open
            && let PreviewUiState::Ready(payload) = state
        {
            effects.push(HostEffect::ShowFloatingPreview(payload));
        }
        effects
    }

    fn dispatch_action(&mut self, action_id: &str, path: &str) -> Vec<HostEffect> {
        self.apply_action_outcome(execute_action(action_id, path))
    }

    fn apply_action_outcome(&mut self, outcome: Result<ActionOutcome>) -> Vec<HostEffect> {
        match outcome {
            Ok(ActionOutcome::NoOp) => Vec::new(),
            Ok(ActionOutcome::DismissPanel) => {
                self.dismiss_transient_state();
                vec![HostEffect::HideFloatingPreview, HostEffect::HidePanel]
            }
            Ok(ActionOutcome::Toast { message, is_error }) => {
                vec![HostEffect::SendToUi(HostToUi::Toast { message, is_error })]
            }
            Ok(ActionOutcome::PushFolderScope { path, name }) => {
                self.handle_push_folder_scope(path, name)
            }
            Ok(ActionOutcome::OpenInlinePreview { path }) => {
                let mut effects = self.open_inline_preview_for_path(path);
                effects.push(self.state_update_effect());
                effects.push(HostEffect::ResizePanel);
                effects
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
        match execute_quick_switch(
            self.dialog_adapter.as_ref(),
            &dialog,
            Path::new(path),
            is_dir,
        ) {
            Ok(
                SwitchOutcome::Switched
                | SwitchOutcome::SwitchedFolder
                | SwitchOutcome::SelectedFile
                | SwitchOutcome::SwitchedDirectoryPreservingName,
            ) => {
                self.dismiss_transient_state();
                vec![HostEffect::HideFloatingPreview, HostEffect::HidePanel]
            }
            Ok(SwitchOutcome::AbortedFocusLost) => {
                self.active_dialog = None;
                self.quick_switch_folders.clear();
                self.refresh_results();
                vec![
                    toast_error("Target file dialog lost focus; Quick Switch aborted"),
                    self.state_update_effect(),
                    HostEffect::ResizePanel,
                ]
            }
            Ok(SwitchOutcome::NoActiveDialog) => {
                self.active_dialog = None;
                self.quick_switch_folders.clear();
                self.refresh_results();
                vec![
                    toast_error("Target file dialog is no longer active"),
                    self.state_update_effect(),
                    HostEffect::ResizePanel,
                ]
            }
            Ok(SwitchOutcome::Unsupported(reason)) => vec![toast_error(reason)],
            Err(err) => vec![toast_error(err.to_string())],
        }
    }

    fn open_inline_preview_for_path(&mut self, path: String) -> Vec<HostEffect> {
        let state = self.render_preview_ui_state(Path::new(&path), self.preview_sheet_index);
        self.overlay = OverlayState::InlinePreview { path };
        self.preview_state = state.clone();
        vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
            state,
        })]
    }

    fn refresh_inline_preview_for_selection(&mut self) -> Vec<HostEffect> {
        let Some(path) = self.selected_preview_path() else {
            self.overlay = OverlayState::None;
            self.preview_state = PreviewUiState::Hidden;
            return vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state: PreviewUiState::Hidden,
            })];
        };
        self.preview_sheet_index = 0;
        self.open_inline_preview_for_path(path)
    }

    fn render_preview_outcome(&self, path: &Path, sheet_index: usize) -> PreviewOutcome {
        let query = (!self.query.trim().is_empty()).then_some(self.query.trim());
        match self.preview_registry.lock() {
            Ok(mut registry) => render_preview(path, query, &mut registry, sheet_index),
            Err(_) => PreviewOutcome::Unavailable {
                path: path.display().to_string(),
                reason: "Preview registry unavailable".to_string(),
            },
        }
    }

    fn render_preview_ui_state(&self, path: &Path, sheet_index: usize) -> PreviewUiState {
        match self.render_preview_outcome(path, sheet_index) {
            PreviewOutcome::Ready(payload) => PreviewUiState::Ready(payload),
            PreviewOutcome::Placeholder {
                name,
                path,
                provider,
            } => PreviewUiState::Placeholder {
                name,
                path,
                provider,
            },
            PreviewOutcome::Unavailable { path, reason } => {
                PreviewUiState::Unavailable { path, reason }
            }
        }
    }

    fn selected_preview_path(&self) -> Option<String> {
        self.results
            .get(self.selected_index)
            .and_then(|row| match row.kind {
                ResultKind::File | ResultKind::QuickSwitchFolder => row.path.clone(),
                _ => None,
            })
    }

    fn active_or_selected_preview_path(&self) -> Option<String> {
        match &self.overlay {
            OverlayState::InlinePreview { path } => Some(path.clone()),
            _ => self.selected_preview_path(),
        }
    }

    pub fn refresh_results(&mut self) {
        let state = QueryState {
            query: self.query.clone(),
            scope_stack: self.scope_stack.clone(),
            mode: self.mode.clone(),
        };
        let mut rows = evaluate_search(&state, &self.engine, &self.apps, &self.settings);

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
                    merged.push(ResultRow {
                        id: format!("qs:{}", folder.path),
                        title: folder.name.clone(),
                        subtitle: folder.path.clone(),
                        path: Some(folder.path.clone()),
                        kind: ResultKind::QuickSwitchFolder,
                        availability: Some("local".to_string()),
                        category_badge: Some(if folder.pinned {
                            "Pinned".to_string()
                        } else {
                            "Explorer".to_string()
                        }),
                        icon_data_uri: None,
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

    fn persist_settings(&self) -> Vec<HostEffect> {
        if let Err(err) = self.settings.save(&self.settings_path) {
            vec![toast_error(format!("Failed to save settings: {err}"))]
        } else {
            Vec::new()
        }
    }

    fn dismiss_transient_state(&mut self) {
        self.overlay = OverlayState::None;
        self.context_items.clear();
        self.preview_state = PreviewUiState::Hidden;
        self.floating_preview_open = false;
        self.ime_composing = false;
        self.active_dialog = None;
        self.quick_switch_folders.clear();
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

#[cfg(windows)]
mod windows_host {
    use super::*;
    use crate::engine::EngineEvent;
    use crate::hotkey::HotKeyRegistration;
    use crate::tray::{CMD_TRAY_QUIT, CMD_TRAY_REINDEX, CMD_TRAY_SHOW, TrayController};
    use crate::webview::{WebViewConfig, WebViewHost};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::mpsc::{self, Receiver, Sender};
    use windows::Win32::Foundation::{
        COLORREF, CloseHandle, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GetLastError, HANDLE,
        HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
    };
    use windows::Win32::Graphics::Dwm::{
        DWM_WINDOW_CORNER_PREFERENCE, DWMWA_USE_IMMERSIVE_DARK_MODE,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute,
    };
    use windows::Win32::Graphics::Gdi::{
        CreateSolidBrush, DeleteObject, GetMonitorInfoW, HBRUSH, HGDIOBJ, MONITOR_DEFAULTTONEAREST,
        MONITORINFO, MonitorFromPoint,
    };
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        FindWindowW, GWLP_USERDATA, GetClientRect, GetCursorPos, GetMessageW, GetWindowLongPtrW,
        IDC_ARROW, IsWindowVisible, LoadCursorW, MSG, PostMessageW, PostQuitMessage,
        RegisterClassExW, SW_HIDE, SW_SHOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER,
        SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
        WA_INACTIVE, WM_ACTIVATE, WM_APP, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_DPICHANGED,
        WM_HOTKEY, WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_NCCREATE, WM_NCDESTROY,
        WM_SETTINGCHANGE, WM_SIZE, WNDCLASSEXW, WS_CAPTION, WS_CLIPCHILDREN, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
    };
    use windows::core::{PCWSTR, w};

    const HOTKEY_ID: i32 = 0x4C55;
    const WM_APP_TRAY: u32 = WM_APP + 1;
    const WM_APP_WEB_MESSAGE: u32 = WM_APP + 2;
    const WM_APP_ENGINE_EVENT: u32 = WM_APP + 3;
    const WM_APP_SHOW_EXISTING: u32 = WM_APP + 4;

    const MAIN_CLASS_NAME: PCWSTR = w!("LumenWinLauncherHost");
    const MAIN_WINDOW_TITLE: PCWSTR = w!("Lumen");
    const FLOATING_CLASS_NAME: PCWSTR = w!("LumenWinFloatingPreview");
    const FLOATING_WINDOW_TITLE: PCWSTR = w!("Lumen Preview");
    const SINGLE_INSTANCE_MUTEX: PCWSTR = w!("Local\\LumenWinLauncher");

    unsafe extern "system" {
        fn CreateMutexW(
            lp_mutex_attributes: *const core::ffi::c_void,
            b_initial_owner: i32,
            lp_name: PCWSTR,
        ) -> *mut core::ffi::c_void;
        fn GetUserDefaultLocaleName(lp_locale_name: *mut u16, cch_locale_name: i32) -> i32;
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

    pub fn enable_per_monitor_dpi() -> bool {
        unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).is_ok() }
    }

    pub fn cursor_monitor_work_area() -> (i32, i32, i32, i32) {
        let mut pt = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
        let monitor = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if unsafe { GetMonitorInfoW(monitor, &mut info).as_bool() } {
            (
                info.rcWork.left,
                info.rcWork.top,
                info.rcWork.right,
                info.rcWork.bottom,
            )
        } else {
            (0, 0, 1920, 1080)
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

    fn apply_window_theme_and_corners(hwnd: HWND, dark_mode: bool) {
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

    struct ShellRuntime {
        hwnd: Cell<isize>,
        floating_hwnd: Cell<isize>,
        core: RefCell<HostCore>,
        main_webview: RefCell<Option<WebViewHost>>,
        floating_webview: RefCell<Option<WebViewHost>>,
        tray: RefCell<TrayController>,
        hotkey: RefCell<Option<HotKeyRegistration>>,
        inbound_rx: Receiver<UiToHost>,
        inbound_tx: Sender<UiToHost>,
        user_data_dir: PathBuf,
        shutting_down: Cell<bool>,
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

        fn register_hotkey(&self, config: HotKeyConfig) {
            let Some(hwnd) = self.main_hwnd() else {
                return;
            };
            // Drop previous registration before attempting the new shortcut.
            *self.hotkey.borrow_mut() = None;
            let reg = HotKeyRegistration::register(Some(hwnd), HOTKEY_ID, config);
            let status = reg.status().clone();
            *self.hotkey.borrow_mut() = Some(reg);
            self.core.borrow_mut().set_hotkey_status(status.clone());
            if let Some(conflict) = status.conflict {
                self.send_to_ui(HostToUi::Toast {
                    message: conflict,
                    is_error: true,
                });
            }
            let state_msg = self.core.borrow().state_update_message();
            self.send_to_ui(state_msg);
        }

        fn send_to_ui(&self, msg: HostToUi) {
            if let Some(wv) = self.main_webview.borrow().as_ref() {
                let _ = wv.post_message(&msg);
            }
        }

        fn reposition_and_resize_main(&self) {
            let Some(hwnd) = self.main_hwnd() else {
                return;
            };
            let logical = self.core.borrow().current_logical_size();
            let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
            let work = cursor_monitor_work_area();
            let (x, y, w, h) = compute_panel_window_rect(work, logical, dpi);
            unsafe {
                let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
            }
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
            let phys_w = scale_logical_px(logical.0, dpi);
            let phys_h = scale_logical_px(logical.1, dpi);
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    phys_w,
                    phys_h,
                    SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            if let Some(wv) = self.main_webview.borrow().as_ref() {
                let _ = wv.resize(phys_w, phys_h);
            }
        }

        fn show_panel(self: &Rc<Self>) {
            let Some(hwnd) = self.main_hwnd() else {
                return;
            };
            let effects = self.core.borrow_mut().prepare_for_show();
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
        }

        fn hide_panel(&self) {
            self.hide_floating_preview();
            if let Some(hwnd) = self.main_hwnd() {
                unsafe {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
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

        fn show_floating_preview(self: &Rc<Self>, payload: PreviewPayload) {
            let Some(floating_hwnd) = self.ensure_floating_window() else {
                self.send_to_ui(HostToUi::Toast {
                    message: "Failed to open floating preview window".to_string(),
                    is_error: true,
                });
                return;
            };

            let dpi = unsafe { GetDpiForWindow(floating_hwnd) }.max(96);
            let logical_w = 820;
            let logical_h = (payload.viewport_height + 44).clamp(360, 760);
            let work = cursor_monitor_work_area();
            let (x, y, w, h) = compute_panel_window_rect(work, (logical_w, logical_h), dpi);
            unsafe {
                let _ = SetWindowPos(floating_hwnd, None, x, y, w, h, SWP_NOZORDER);
                let _ = ShowWindow(floating_hwnd, SW_SHOW);
                let _ = SetForegroundWindow(floating_hwnd);
            }

            let needs_create = self.floating_webview.borrow().is_none();
            if needs_create {
                let registry = self.core.borrow().preview_registry();
                let config = WebViewConfig {
                    parent_hwnd: floating_hwnd,
                    user_data_dir: self.user_data_dir.clone(),
                    initial_url: payload.url.clone(),
                    enable_web_messages: false,
                    registry,
                    inbound_tx: self.inbound_tx.clone(),
                    notify_msg: WM_APP_WEB_MESSAGE,
                };
                match WebViewHost::create(config) {
                    Ok(host) => {
                        *self.floating_webview.borrow_mut() = Some(host);
                    }
                    Err(err) => {
                        self.core.borrow_mut().set_floating_preview_open(false);
                        self.send_to_ui(HostToUi::Toast {
                            message: format!("Floating preview failed: {err}"),
                            is_error: true,
                        });
                        return;
                    }
                }
            } else if let Some(wv) = self.floating_webview.borrow().as_ref() {
                let _ = wv.navigate(&payload.url);
                let _ = wv.set_visible(true);
            }

            let mut client = RECT::default();
            unsafe {
                let _ = GetClientRect(floating_hwnd, &mut client);
            }
            if let Some(wv) = self.floating_webview.borrow().as_ref() {
                let _ = wv.resize(client.right.max(1), client.bottom.max(1));
            }
        }

        fn hide_floating_preview(&self) {
            self.core.borrow_mut().set_floating_preview_open(false);
            if let Some(wv) = self.floating_webview.borrow().as_ref() {
                let _ = wv.set_visible(false);
            }
            if let Some(floating_hwnd) = self.floating_hwnd() {
                unsafe {
                    let _ = ShowWindow(floating_hwnd, SW_HIDE);
                }
            }
            if let Some(main_hwnd) = self.main_hwnd()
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
                    self.main_hwnd(),
                    None,
                    Some(hinstance),
                    Some(raw_ptr),
                )
                .ok()?
            };
            let dark_mode = is_dark_mode_enabled();
            apply_window_theme_and_corners(hwnd, dark_mode);
            self.floating_hwnd.set(hwnd.0 as isize);
            Some(hwnd)
        }

        fn drain_inbound_messages(self: &Rc<Self>) {
            while let Ok(msg) = self.inbound_rx.try_recv() {
                let effects = self.core.borrow_mut().handle_ui_message(msg);
                self.execute_effects(effects);
            }
        }

        fn execute_effects(self: &Rc<Self>, effects: Vec<HostEffect>) {
            for effect in effects {
                match effect {
                    HostEffect::SendToUi(msg) => self.send_to_ui(msg),
                    HostEffect::ResizePanel => self.resize_main_only(),
                    HostEffect::HidePanel => self.hide_panel(),
                    HostEffect::ShowFloatingPreview(payload) => {
                        self.show_floating_preview(payload);
                    }
                    HostEffect::HideFloatingPreview => self.hide_floating_preview(),
                    HostEffect::RebindHotKey(cfg) => self.register_hotkey(cfg),
                }
            }
        }

        fn shutdown(&self) {
            if self.shutting_down.replace(true) {
                return;
            }
            self.tray.borrow_mut().remove();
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
                    let _ = DestroyWindow(mh);
                }
            }
        }
    }

    pub fn run_desktop_shell() -> Result<()> {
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
        let _com = ComStaGuard::enter()?;

        let hinstance: HINSTANCE = unsafe { GetModuleHandleW(None)? }.into();
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW)? };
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
            hCursor: cursor,
            hbrBackground: bg_brush.0,
            lpszClassName: MAIN_CLASS_NAME,
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&main_cls) } == 0 {
            return Err(windows::core::Error::from_thread().into());
        }

        let float_cls = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(floating_wnd_proc),
            hInstance: hinstance,
            hCursor: cursor,
            hbrBackground: bg_brush.0,
            lpszClassName: FLOATING_CLASS_NAME,
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&float_cls) } == 0 {
            return Err(windows::core::Error::from_thread().into());
        }

        let settings_path = WinSettings::default_path();
        let settings = WinSettings::load(&settings_path).unwrap_or_default();
        let engine = EngineHandle::open_default()?;
        let apps = AppCatalog::discover();
        let locale = settings.locale.clone().unwrap_or_else(detect_user_locale);

        let core = HostCore::new(
            engine.clone(),
            apps,
            settings,
            settings_path,
            Box::new(crate::quick_switch::Win32DialogAdapter),
            dark_mode,
            locale,
        );

        let (inbound_tx, inbound_rx) = mpsc::channel();
        let user_data_dir = crate::webview::default_user_data_dir();

        let runtime = Rc::new(ShellRuntime {
            hwnd: Cell::new(0),
            floating_hwnd: Cell::new(0),
            core: RefCell::new(core),
            main_webview: RefCell::new(None),
            floating_webview: RefCell::new(None),
            tray: RefCell::new(TrayController::new()),
            hotkey: RefCell::new(None),
            inbound_rx,
            inbound_tx: inbound_tx.clone(),
            user_data_dir: user_data_dir.clone(),
            shutting_down: Cell::new(false),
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
        apply_window_theme_and_corners(hwnd, dark_mode);

        // Install system tray icon and global hotkey.
        runtime.tray.borrow_mut().install(hwnd, WM_APP_TRAY)?;
        let hotkey_cfg = runtime.core.borrow().hotkey_config();
        runtime.register_hotkey(hotkey_cfg);

        // Embed locked-down WebView2 UI surface.
        let registry = runtime.core.borrow().preview_registry();
        let webview_host = WebViewHost::create(WebViewConfig {
            parent_hwnd: hwnd,
            user_data_dir,
            initial_url: UI_ORIGIN.to_string(),
            enable_web_messages: true,
            registry,
            inbound_tx,
            notify_msg: WM_APP_WEB_MESSAGE,
        })
        .context("create launcher WebView2 host")?;
        *runtime.main_webview.borrow_mut() = Some(webview_host);

        // Start in-process background scanner + watcher notifying UI thread via PostMessageW.
        let hwnd_raw = hwnd.0 as isize;
        engine.ensure_background_watch(move |_event: EngineEvent| {
            let target = HWND(hwnd_raw as *mut core::ffi::c_void);
            unsafe {
                let _ = PostMessageW(Some(target), WM_APP_ENGINE_EVENT, WPARAM(0), LPARAM(0));
            }
        });

        // Show panel initially or wait for hotkey? Keep ready and show on first launch!
        runtime.show_panel();

        let mut msg = MSG::default();
        while unsafe { GetMessageW(&mut msg, None, 0, 0).as_bool() } {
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
            WM_APP_SHOW_EXISTING => {
                runtime.show_panel();
                LRESULT(0)
            }
            WM_APP_TRAY => {
                runtime.tray.borrow().handle_callback(hwnd, lparam);
                LRESULT(0)
            }
            WM_APP_WEB_MESSAGE => {
                runtime.drain_inbound_messages();
                LRESULT(0)
            }
            WM_APP_ENGINE_EVENT => {
                runtime.core.borrow_mut().refresh_results();
                let msg = runtime.core.borrow().state_update_message();
                runtime.send_to_ui(msg);
                let idx_status = runtime.core.borrow().engine().status();
                let tip = if idx_status.indexing {
                    "Lumen (Indexing...)".to_string()
                } else {
                    format!("Lumen ({} items)", idx_status.total_items)
                };
                runtime.tray.borrow().update_tooltip(&tip);
                LRESULT(0)
            }
            WM_COMMAND => {
                let cmd = (wparam.0 & 0xFFFF) as u16;
                match cmd {
                    CMD_TRAY_SHOW => runtime.show_panel(),
                    CMD_TRAY_REINDEX => {
                        let engine = runtime.core.borrow().engine().clone();
                        let hwnd_raw = hwnd.0 as isize;
                        engine.trigger_reindex(move |_| {
                            let target = HWND(hwnd_raw as *mut core::ffi::c_void);
                            unsafe {
                                let _ = PostMessageW(
                                    Some(target),
                                    WM_APP_ENGINE_EVENT,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                        });
                    }
                    CMD_TRAY_QUIT => {
                        runtime.shutdown();
                        unsafe { PostQuitMessage(0) };
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_IME_STARTCOMPOSITION => {
                runtime.core.borrow_mut().set_ime_composing(true);
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_IME_ENDCOMPOSITION => {
                runtime.core.borrow_mut().set_ime_composing(false);
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
            WM_ACTIVATE => {
                let state = (wparam.0 & 0xFFFF) as u32;
                if state == WA_INACTIVE {
                    let keep_open = {
                        let core = runtime.core.borrow();
                        core.ime_composing() || core.floating_preview_open()
                    };
                    let activating_floating = runtime
                        .floating_hwnd()
                        .is_some_and(|fh| fh.0 as isize == lparam.0);
                    if !keep_open && !activating_floating {
                        runtime.hide_panel();
                    }
                }
                LRESULT(0)
            }
            WM_DPICHANGED => {
                runtime.reposition_and_resize_main();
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
            WM_SETTINGCHANGE => {
                let dark = is_dark_mode_enabled();
                apply_window_theme_and_corners(hwnd, dark);
                if let Some(fh) = runtime.floating_hwnd() {
                    apply_window_theme_and_corners(fh, dark);
                }
                runtime.core.borrow_mut().set_dark_mode(dark);
                let msg = runtime.core.borrow().state_update_message();
                runtime.send_to_ui(msg);
                LRESULT(0)
            }
            WM_CLOSE => {
                runtime.hide_panel();
                LRESULT(0)
            }
            WM_DESTROY => {
                runtime.tray.borrow_mut().remove();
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
                runtime.hide_floating_preview();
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
    dpi_and_geometry: serde_json::Value,
    hotkey: serde_json::Value,
    app_catalog: serde_json::Value,
    engine_and_search: serde_json::Value,
    preview: serde_json::Value,
    webview_lockdown: serde_json::Value,
    quick_switch: serde_json::Value,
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

    let quick_switch = serde_json::json!({
        "ok": true,
        "mock_dialog_detected": true,
        "mock_switch_completed": true,
        "live_dialog_detected": live_dialog_detected,
        "explorer_folders_count": explorer_folders.len(),
    });

    let report = SmokeReport {
        ok: true,
        platform: if cfg!(windows) {
            "windows"
        } else {
            "non_windows"
        },
        dpi_and_geometry,
        hotkey,
        app_catalog,
        engine_and_search,
        preview,
        webview_lockdown,
        quick_switch,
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

    let row_bytes = 1 + (width as usize) * 3;
    let mut raw = vec![0u8; row_bytes * (height as usize)];
    for y in 0..height as usize {
        let row_start = y * row_bytes;
        raw[row_start] = 0; // filter None
        for x in 0..width as usize {
            let px = row_start + 1 + x * 3;
            raw[px] = 0x9A;
            raw[px + 1] = 0x62;
            raw[px + 2] = 0x20;
        }
    }

    // Stored-block zlib stream (valid DEFLATE with zero external crate needed).
    let len = raw.len() as u16;
    let nlen = !len;
    let mut zlib = Vec::with_capacity(2 + 5 + raw.len() + 4);
    zlib.extend_from_slice(&[0x78, 0x01, 0x01]);
    zlib.extend_from_slice(&len.to_le_bytes());
    zlib.extend_from_slice(&nlen.to_le_bytes());
    zlib.extend_from_slice(&raw);
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    push_chunk(&mut png, b"IHDR", &ihdr);
    push_chunk(&mut png, b"IDAT", &zlib);
    push_chunk(&mut png, b"IEND", &[]);
    png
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
        assert!(moved.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::StateUpdate {
                selected_index: 0,
                ..
            })
        )));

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
}
