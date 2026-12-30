//! `HostCore` state container, panel geometry, settings snapshots, and virtual icon URLs.

use super::*;

#[derive(Clone, Debug)]
pub(super) enum PendingAsyncUiReply {
    Settings(HostToUi),
    Agent(HostToUi),
}

struct ResolvedPanelClipboardState {
    panel_mode: &'static str,
    clipboard_items: Vec<crate::protocol::ClipboardItemView>,
    clipboard_filter: Option<String>,
    clipboard_explicit_filter: Option<String>,
    clipboard_sort: lumen_domain::SearchSort,
    clipboard_explicit_sort: Option<lumen_domain::SearchSort>,
}

/// Pure, cross-platform state controller behind the Win32 + WebView2 launcher host.
pub struct HostCore {
    pub(super) engine: EngineHandle,
    pub(super) apps: Arc<AppCatalog>,
    pub(super) settings: Arc<WinSettings>,
    pub(super) settings_path: PathBuf,
    pub(super) data_dir: PathBuf,
    pub(super) dialog_adapter: Box<dyn DialogAdapter>,
    pub(super) preview_registry: Arc<Mutex<PreviewResourceRegistry>>,
    pub(super) file_icons: Arc<FileIconCache>,
    pub(super) frecency: Arc<FrecencyStore>,
    pub(super) currency_store: CurrencyRateStore,
    pub(super) snippets: SnippetLibrary,
    pub(super) clipboard: ClipboardHistoryStore,
    pub(super) clipboard_writer: crate::clipboard::ClipboardAsyncWriter,
    pub(super) clipboard_tracker: Arc<Mutex<ClipboardTracker>>,
    pub(super) file_sort: lumen_domain::SearchSort,
    pub(super) file_sort_menu_open: bool,
    pub(super) clipboard_filter: lumen_domain::clipboard_search::ClipboardKindFilter,
    pub(super) clipboard_sort: lumen_domain::SearchSort,
    pub(super) clipboard_enriched_query_gen: u64,
    pub(super) clipboard_enriched_hits: Vec<lumen_domain::clipboard_search::ClipboardSearchHit>,
    pub(super) clipboard_ocr_attempted_ids: HashSet<String>,
    pub(super) clipboard_backfill_progress: Option<ClipboardBackfillProgress>,
    pub(super) clipboard_backfill_in_flight: bool,
    pub(super) clipboard_backfill_cancel: Arc<AtomicBool>,
    pub(super) clipboard_deleted_during_backfill: bool,
    pub(super) bookmarks: BookmarkLibrary,
    pub(super) browser_tabs: Arc<BrowserTabCache>,
    pub(super) browser_tab_provider: Arc<dyn BrowserTabProvider>,
    pub(super) scripts: ScriptCatalog,
    pub(super) secrets: SecretStore,
    pub(super) captured_context: Option<Arc<CapturedContext>>,
    pub(super) last_foreground_hwnd: isize,
    pub(super) file_diagnosis: Option<FileDiagnosisView>,
    pub(super) content_scope_preview: Option<ContentScopePreviewView>,
    pub(super) cached_external_volumes: Option<Vec<ExternalVolumeView>>,
    pub(super) pending_snippet_prefill: Option<String>,
    pub(super) query: String,
    pub(super) scope_stack: Vec<ScopeBreadcrumb>,
    pub(super) mode: Option<String>,
    pub(super) results: Vec<ResultRow>,
    pub(super) selected_index: usize,
    pub(super) overlay: OverlayState,
    pub(super) context_items: Vec<ContextActionItem>,
    pub(super) context_menu_dialog: Option<DialogContext>,
    pub(super) preview_state: PreviewUiState,
    pub(super) preview_sheet_index: usize,
    pub(super) preview_pdf_page: usize,
    pub(super) floating_preview_open: bool,
    pub(super) floating_preview_state: PreviewUiState,
    pub(super) floating_preview_from_explorer: bool,
    pub(super) preview_session: PreviewSession,
    pub(super) ai_card_open: bool,
    pub(super) script_card_open: bool,
    pub(super) script_arg_prompt_open: bool,
    pub(super) ime_composing: bool,
    pub(super) hotkey_status: HotKeyStatus,
    pub(super) clipboard_hotkey_status: Option<HotKeyStatus>,
    pub(super) tiling_hotkey_statuses:
        std::collections::HashMap<lumen_domain::window_layout::TilingHotkeyAction, HotKeyStatus>,
    pub(super) hotkey_recording: bool,
    pub(super) panel_keybinding_recording: bool,
    pub(super) pending_keybinding_conflict: Option<crate::protocol::KeybindingConflictView>,
    pub(super) system_dark_mode: bool,
    pub(super) system_locale: String,
    pub(super) locale: String,
    pub(super) active_dialog: Option<DialogContext>,
    pub(super) quick_switch_folders: Vec<QuickSwitchFolder>,
    pub(super) quick_switch_mru: Vec<QuickSwitchFolder>,
    pub(super) quick_switch_clipboard_dir: Option<QuickSwitchFolder>,
    pub(super) search_gen: Arc<AtomicU64>,
    pub(super) client_query_gen: u64,
    pub(super) results_gen: u64,
    pub(super) pending_force_query_sync: AtomicBool,
    pub(super) main_dom_ready: bool,
    pub(super) pending_wake_id: std::cell::Cell<Option<u64>>,
    pub(super) wake_telemetry: crate::webview::WakeTelemetry,
    pub(super) preview_render_gen: Arc<AtomicU64>,
    pub(super) preview_hydration_gen: u64,
    pub(super) preview_hydration_cancel: Arc<AtomicBool>,
    pub(super) ai_request_gen: u64,
    pub(super) ai_cancel: Arc<AtomicBool>,
    pub(super) cached_mft_volumes: Vec<NtfsVolumeInfo>,
    pub(super) cached_ocr_languages: Vec<String>,
    pub(super) cached_gemma_home: Option<GemmaHomeStatus>,
    pub(super) cached_gemma_counts: (u64, u64),
    pub(super) gemma_downloading: bool,
    pub(super) gemma_uninstalling: bool,
    pub(super) gemma_indexing: bool,
    pub(super) gemma_progress_pct: Option<u8>,
    pub(super) gemma_status_msg: Option<String>,
    pub(super) gemma_cancel: Arc<AtomicBool>,
    pub(super) local_openai_test_result: Option<String>,
    #[cfg(test)]
    pub(super) gemma_home_override: Option<PathBuf>,
    pub(super) update_status: UpdateStatusView,
    pub(super) update_manifest: Option<WindowsReleaseManifest>,
    pub(super) update_cancel: Arc<AtomicBool>,
    pub(super) last_update_check_at: Option<u64>,
    pub(super) settings_window_visible: bool,
    pub(super) backdrop_active: bool,
    pub(super) settings_backdrop_active: bool,
    pub(super) agent_backdrop_active: bool,
    pub(super) agent_runtime: Option<Arc<lumen::agent::AgentRuntime>>,
    pub(super) last_transient_qa: Option<lumen::agent::types::TransientTurnSnapshot>,
    pub(super) pending_agent_session_id: Option<String>,
    pub(super) pending_agent_draft_prompt: Option<String>,
    pub(super) pending_agent_attached_files: Vec<String>,
    pub(super) show_generation: u64,
    pub(super) context_stripped_in_show: bool,
    pub(super) dialog_dismissed_in_show: bool,
    pub(super) cold_selection_retried_in_show: bool,
    pub(super) recent_files_pending_in_show: bool,
    pub(super) quick_tour_open: bool,
    pub(super) image_search_limit: usize,
    pub(super) image_search_loading_more: bool,
    pub(super) has_more_images: bool,
    pub(super) pending_preserve_scroll: std::cell::Cell<bool>,
    pub(super) search_diagnostic: Option<crate::protocol::SearchDiagnostic>,
    pub(super) diagnostics: lumen_domain::diagnostics::DiagnosticRingBuffer,
    pub(super) pending_async_replies: Arc<Mutex<Vec<PendingAsyncUiReply>>>,
    pub(super) explorer_fayt_origin: Option<crate::explorer_fayt::ExplorerFaytOrigin>,
    pub(super) fayt_unindexed_cache: Option<crate::explorer_fayt::FaytWalkResult>,
    pub(super) fayt_unindexed_folder: Option<String>,
    pub(super) fayt_walk_gen: u64,
    pub(super) fayt_walk_cancel: Arc<AtomicBool>,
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
        let clipboard_hotkey_status =
            normalized_settings
                .clipboard_hotkey
                .map(|cfg| HotKeyStatus {
                    active: false,
                    shortcut: cfg.format_shortcut(),
                    conflict: None,
                });
        let tiling_hotkey_statuses = normalized_settings
            .tiling_hotkeys
            .configured_entries()
            .into_iter()
            .map(|(action, cfg)| {
                (
                    action,
                    HotKeyStatus {
                        active: false,
                        shortcut: cfg.format_shortcut(),
                        conflict: None,
                    },
                )
            })
            .collect();
        let resolved_locale = normalized_settings
            .locale
            .clone()
            .unwrap_or_else(|| locale.clone());

        let mut core = Self {
            engine,
            apps: Arc::new(apps),
            settings: Arc::new(normalized_settings),
            settings_path,
            data_dir,
            dialog_adapter,
            preview_registry: Arc::new(Mutex::new(PreviewResourceRegistry::new())),
            file_icons: Arc::new(FileIconCache::new()),
            frecency: Arc::new(frecency),
            currency_store,
            snippets,
            clipboard,
            clipboard_writer: crate::clipboard::ClipboardAsyncWriter::new(),
            clipboard_tracker: Arc::new(Mutex::new(ClipboardTracker::new(initial_clipboard_seq()))),
            file_sort: lumen_domain::SearchSort::Relevance,
            file_sort_menu_open: false,
            clipboard_filter: lumen_domain::clipboard_search::ClipboardKindFilter::All,
            clipboard_sort: lumen_domain::SearchSort::Relevance,
            clipboard_enriched_query_gen: 0,
            clipboard_enriched_hits: Vec::new(),
            clipboard_ocr_attempted_ids: HashSet::new(),
            clipboard_backfill_progress: None,
            clipboard_backfill_in_flight: false,
            clipboard_backfill_cancel: Arc::new(AtomicBool::new(false)),
            clipboard_deleted_during_backfill: false,
            bookmarks,
            browser_tabs: Arc::new(BrowserTabCache::new()),
            browser_tab_provider: default_browser_tab_provider(),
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
            context_menu_dialog: None,
            preview_state: PreviewUiState::Hidden,
            preview_sheet_index: 0,
            preview_pdf_page: 0,
            floating_preview_open: false,
            floating_preview_state: PreviewUiState::Hidden,
            floating_preview_from_explorer: false,
            preview_session: PreviewSession::default(),
            ai_card_open: false,
            script_card_open: false,
            script_arg_prompt_open: false,
            ime_composing: false,
            hotkey_status,
            clipboard_hotkey_status,
            tiling_hotkey_statuses,
            hotkey_recording: false,
            panel_keybinding_recording: false,
            pending_keybinding_conflict: None,
            system_dark_mode: dark_mode,
            system_locale: locale,
            locale: resolved_locale,
            active_dialog: None,
            quick_switch_folders: Vec::new(),
            quick_switch_mru: Vec::new(),
            quick_switch_clipboard_dir: None,
            search_gen: Arc::new(AtomicU64::new(0)),
            client_query_gen: 0,
            results_gen: 0,
            pending_force_query_sync: AtomicBool::new(false),
            main_dom_ready: false,
            pending_wake_id: std::cell::Cell::new(None),
            wake_telemetry: crate::webview::WakeTelemetry::new(),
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
            gemma_uninstalling: false,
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
            agent_backdrop_active: false,
            agent_runtime: None,
            last_transient_qa: None,
            pending_agent_session_id: None,
            pending_agent_draft_prompt: None,
            pending_agent_attached_files: Vec::new(),
            show_generation: 0,
            context_stripped_in_show: false,
            dialog_dismissed_in_show: false,
            cold_selection_retried_in_show: false,
            recent_files_pending_in_show: false,
            quick_tour_open: false,
            image_search_limit: crate::search::INITIAL_IMAGE_SEARCH_LIMIT,
            image_search_loading_more: false,
            has_more_images: false,
            pending_preserve_scroll: std::cell::Cell::new(false),
            search_diagnostic: None,
            diagnostics: lumen_domain::diagnostics::DiagnosticRingBuffer::new(),
            pending_async_replies: Arc::new(Mutex::new(Vec::new())),
            explorer_fayt_origin: None,
            fayt_unindexed_cache: None,
            fayt_unindexed_folder: None,
            fayt_walk_gen: 0,
            fayt_walk_cancel: Arc::new(AtomicBool::new(false)),
        };
        core.record_diagnostic(
            "INFO",
            "startup",
            format!(
                "Lumen Windows {} (build {}) arch={} mode={}",
                env!("CARGO_PKG_VERSION"),
                Self::app_build_number(),
                std::env::consts::ARCH,
                if crate::paths::is_portable() {
                    "portable"
                } else {
                    "standard"
                },
            ),
        );
        if !core.settings.onboarding_completed
            && (core.engine.cached_status().total_items > 0
                || !core.engine.cached_scope_view().content_roots.is_empty()
                || !core.settings.ai_providers.is_empty())
        {
            core.settings_mut().onboarding_completed = true;
        }
        core.sync_engine_embedding_config();
        core.engine
            .set_mft_enabled(core.settings.mft_acceleration_enabled);
        if core.engine.file_indexing_enabled() != core.settings.file_indexing_enabled {
            core.engine
                .set_file_indexing_enabled(core.settings.file_indexing_enabled);
        }
        let _ = core.sweep_expired_clipboard_items(current_unix_ms());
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

    /// Resolves the current Agent Web Search & Fetch configuration with its DPAPI-stored API key.
    pub fn resolved_web_search_config(&self) -> crate::settings::WinWebSearchSettings {
        self.settings
            .resolved_web_search_config_with_secrets(&self.secrets)
    }

    pub(super) fn drain_pending_async_replies(&self, effects: &mut Vec<HostEffect>) {
        let drained = {
            let mut guard = self
                .pending_async_replies
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *guard)
        };
        for reply in drained {
            match reply {
                PendingAsyncUiReply::Settings(msg) => {
                    effects.push(HostEffect::SendToSettings(msg));
                }
                PendingAsyncUiReply::Agent(msg) => {
                    effects.push(HostEffect::SendToAgent(msg));
                }
            }
        }
    }

    pub(super) fn settings_mut(&mut self) -> &mut WinSettings {
        Arc::make_mut(&mut self.settings)
    }

    pub(super) fn frecency_mut(&mut self) -> &mut FrecencyStore {
        Arc::make_mut(&mut self.frecency)
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn image_search_limit(&self) -> usize {
        self.image_search_limit
    }

    pub fn is_image_search_loading_more(&self) -> bool {
        self.image_search_loading_more
    }

    pub fn has_more_images(&self) -> bool {
        self.has_more_images
    }

    pub(super) fn reset_image_search_pagination(&mut self) {
        self.image_search_limit = crate::search::INITIAL_IMAGE_SEARCH_LIMIT;
        self.image_search_loading_more = false;
        self.has_more_images = false;
        self.pending_preserve_scroll.set(false);
    }

    pub(super) fn is_active_image_search_query(&self) -> bool {
        if self.is_clipboard_panel_mode() {
            return false;
        }
        let state = QueryState {
            query: self.query.clone(),
            scope_stack: self.scope_stack.clone(),
            mode: self.mode.clone(),
        };
        crate::search::parse_active_image_subquery(&state).is_some()
    }

    pub fn clipboard_tracker_handle(&self) -> Arc<Mutex<ClipboardTracker>> {
        Arc::clone(&self.clipboard_tracker)
    }

    pub fn hotkey_config(&self) -> HotKeyConfig {
        self.settings.hotkey
    }

    pub fn clipboard_hotkey_config(&self) -> Option<HotKeyConfig> {
        self.settings.clipboard_hotkey
    }

    pub fn tiling_hotkeys_config(&self) -> crate::settings::TilingHotkeysConfig {
        self.settings.tiling_hotkeys
    }

    pub fn browser_tabs_handle(&self) -> Arc<BrowserTabCache> {
        Arc::clone(&self.browser_tabs)
    }

    pub fn browser_tab_provider_handle(&self) -> Arc<dyn BrowserTabProvider> {
        Arc::clone(&self.browser_tab_provider)
    }

    pub fn set_browser_tab_provider(&mut self, provider: Arc<dyn BrowserTabProvider>) {
        self.browser_tab_provider = provider;
        self.browser_tabs.invalidate();
    }

    pub fn set_tiling_hotkey_status(
        &mut self,
        action: lumen_domain::window_layout::TilingHotkeyAction,
        status: Option<HotKeyStatus>,
    ) {
        if let Some(ref st) = status
            && !st.active
            && let Some(conflict) = st.conflict.as_deref()
        {
            self.record_diagnostic(
                "WARN",
                "tiling_hotkey",
                format!(
                    "registration failed for {} ({}): {conflict}",
                    action.as_str(),
                    st.shortcut
                ),
            );
        }
        match status {
            Some(st) => {
                self.tiling_hotkey_statuses.insert(action, st);
            }
            None => {
                self.tiling_hotkey_statuses.remove(&action);
            }
        }
    }

    pub fn handle_tiling_hotkey_rebind_failed(
        &mut self,
        action: lumen_domain::window_layout::TilingHotkeyAction,
        prev_cfg: Option<HotKeyConfig>,
        prev_status: Option<HotKeyStatus>,
        toast_msg: String,
    ) -> Vec<HostEffect> {
        self.settings_mut().tiling_hotkeys.set(action, prev_cfg);
        self.set_tiling_hotkey_status(action, prev_status);
        let mut effects = self.persist_settings();
        effects.push(self.settings_snapshot_effect());
        effects.push(toast_error(toast_msg));
        effects
    }

    /// Sweeps unpinned sensitive clipboard items whose TTL has elapsed (`#168`),
    /// scheduling an asynchronous disk flush and pruning stale clipboard vectors whenever expired
    /// entries are evicted.
    pub fn sweep_expired_clipboard_items(&mut self, now_ms: u64) -> usize {
        let removed = self.clipboard.purge_expired(now_ms);
        if removed > 0 {
            self.note_clipboard_vectors_mutated();
            self.schedule_clipboard_save();
            self.prune_clipboard_vectors_to_live();
        }
        removed
    }

    /// Cancels any active background clipboard backfill and clears its UI progress status.
    pub fn cancel_clipboard_backfill(&mut self) {
        self.clipboard_backfill_cancel
            .store(true, Ordering::Release);
        self.clipboard_backfill_in_flight = false;
        self.clipboard_backfill_progress = None;
        self.clipboard_deleted_during_backfill = false;
    }

    /// Marks that clipboard entries were removed/mutated while a backfill job was running so
    /// the completion handler prunes any vectors written concurrently for removed clips.
    pub(super) fn note_clipboard_vectors_mutated(&mut self) {
        if self.clipboard_backfill_in_flight {
            self.clipboard_deleted_during_backfill = true;
        }
    }

    /// Short localized progress pill text shown inside `#clipboard-filter-bar` ONLY while
    /// background clipboard backfill is actively running, else `None`.
    pub fn clipboard_indexing_status_text(&self) -> Option<String> {
        let progress = self.clipboard_backfill_progress?;
        if progress.done || progress.total == 0 {
            return None;
        }
        let indexed = progress.indexed.min(progress.total).to_string();
        let total = progress.total.to_string();
        Some(crate::i18n::t_fmt(
            self.locale(),
            "clipboard.backfill.indexing",
            &[("indexed", indexed.as_str()), ("total", total.as_str())],
        ))
    }

    /// Path to the private per-user clipboard semantic vector cache (`clipboard-vectors.sqlite`).
    pub fn clipboard_vectors_db_path(&self) -> PathBuf {
        self.data_dir.join("clipboard-vectors.sqlite")
    }

    /// Computes zero-toggle auto-enabled clipboard enrichment capabilities:
    /// `(allow_file_body, allow_text_semantic, allow_image_semantic, auto_background_ocr)`.
    pub fn clipboard_capabilities(&self) -> (bool, bool, bool, bool) {
        let allow_file_body = self.settings.file_indexing_enabled;
        let gemma_model_ready = self.cached_gemma_home.as_ref().map_or_else(
            || self.engine.gemma_model_assets_ready(),
            |st| st.has_model && st.has_runtime,
        );
        let allow_text_semantic = self.settings.gemma_semantic_enabled
            && (gemma_model_ready
                || crate::settings::normalize_embedding_backend(&self.settings.embedding_backend)
                    == "local_openai");
        let allow_image_semantic = self.engine.clipboard_image_semantic_ready();
        let auto_background_ocr = self.settings.clipboard_enabled
            && (self.settings.file_indexing_enabled
                || self.settings.gemma_semantic_enabled
                || allow_image_semantic);
        (
            allow_file_body,
            allow_text_semantic,
            allow_image_semantic,
            auto_background_ocr,
        )
    }

    pub(super) fn clipboard_query_tail(&self) -> Option<&str> {
        if self.active_dialog.is_some() {
            return None;
        }
        if self.mode.as_deref() == Some("clipboard") {
            Some(self.query.trim())
        } else if self.scope_stack.is_empty() {
            clipboard_command_tail(&self.query)
        } else {
            None
        }
    }

    pub(super) fn invalidate_clipboard_enriched_hits(&mut self) {
        self.clipboard_enriched_query_gen =
            self.clipboard_enriched_query_gen.wrapping_add(1).max(1);
        self.clipboard_enriched_hits.clear();
    }

    pub(super) fn reset_clipboard_search_state(&mut self) {
        self.clipboard_filter = lumen_domain::clipboard_search::ClipboardKindFilter::All;
        self.clipboard_sort = lumen_domain::SearchSort::Relevance;
        self.invalidate_clipboard_enriched_hits();
    }

    pub(super) fn effective_file_sort(&self) -> lumen_domain::SearchSort {
        if self.active_dialog.is_some() || self.is_clipboard_panel_mode() {
            return lumen_domain::SearchSort::Relevance;
        }
        let active_scope = self.scope_stack.last().map(|c| c.path.as_str());
        crate::search::effective_file_sort_for_query(&self.query, active_scope, self.file_sort)
    }

    pub(super) fn effective_clipboard_sort(&self) -> lumen_domain::SearchSort {
        let Some(tail) = self.clipboard_query_tail() else {
            return self.clipboard_sort;
        };
        lumen_domain::clipboard_search::parse_clipboard_query_at_with_sort(
            tail,
            self.clipboard_filter,
            self.clipboard_sort,
            None,
            0,
        )
        .sort
    }

    pub(super) fn compute_clipboard_views(
        &self,
        tail: &str,
    ) -> (
        lumen_domain::clipboard_search::EffectiveClipboardQuery,
        Vec<crate::protocol::ClipboardItemView>,
    ) {
        if !self.settings.clipboard_enabled {
            let effective = lumen_domain::clipboard_search::parse_clipboard_query_at_with_sort(
                tail,
                self.clipboard_filter,
                self.clipboard_sort,
                Some(current_unix_ms()),
                crate::clipboard::local_tz_offset_secs(),
            );
            return (effective, Vec::new());
        }
        let limit = self.settings.clipboard_limit;
        let (effective, lexical_hits) = self.clipboard.search_lexical_hits_with_sort(
            tail,
            self.clipboard_filter,
            self.clipboard_sort,
            limit,
        );
        let has_terms = !effective.terms.is_empty();
        let final_hits = if has_terms && !self.clipboard_enriched_hits.is_empty() {
            if effective.sort.is_explicit() {
                let meta_by_id = self.clipboard.sort_metadata_map();
                lumen_domain::clipboard_search::fuse_clipboard_hits_sorted(
                    lexical_hits,
                    self.clipboard_enriched_hits.clone(),
                    &meta_by_id,
                    effective.sort,
                    limit,
                )
            } else {
                lumen_domain::clipboard_search::fuse_clipboard_hits(
                    lexical_hits,
                    self.clipboard_enriched_hits.clone(),
                    limit,
                )
            }
        } else {
            lexical_hits
        };
        let views = self.clipboard.hydrate_hits(&final_hits, has_terms);
        (effective, views)
    }

    pub(super) fn prune_clipboard_vectors_to_live(&self) {
        let vectors_db = self.clipboard_vectors_db_path();
        if !vectors_db.exists() {
            return;
        }
        let live_ids: Vec<String> = self
            .clipboard
            .items
            .iter()
            .filter(|item| !item.is_sensitive_for_indexing())
            .map(|item| item.id.clone())
            .collect();
        let _ = self.engine.prune_clipboard_vectors(&vectors_db, &live_ids);
    }

    pub(super) fn delete_clipboard_vectors_for_ids(&self, ids: &[String]) {
        if ids.is_empty() {
            return;
        }
        let vectors_db = self.clipboard_vectors_db_path();
        if vectors_db.exists() {
            let _ = self.engine.delete_clipboard_vectors(&vectors_db, ids);
        }
    }

    pub(super) fn clear_all_clipboard_vectors(&self) {
        self.clipboard_backfill_cancel
            .store(true, Ordering::Release);
        let vectors_db = self.clipboard_vectors_db_path();
        if vectors_db.exists() {
            let _ = self.engine.clear_clipboard_vectors(&vectors_db);
        }
    }

    /// Plans off-UI-thread background OCR and semantic vectorization effects for a newly captured
    /// clipboard entry, strictly skipping sensitive/expiring items.
    pub fn plan_clipboard_capture_effects(
        &self,
        outcome: &crate::clipboard::ClipboardRecordOutcome,
        sensitive: bool,
    ) -> Vec<HostEffect> {
        if sensitive || !self.settings.clipboard_enabled {
            return Vec::new();
        }
        let crate::clipboard::ClipboardRecordOutcome::Recorded(item) = outcome else {
            return Vec::new();
        };
        if item.is_sensitive_for_indexing() {
            return Vec::new();
        }
        let (_, allow_text_semantic, allow_image_semantic, auto_background_ocr) =
            self.clipboard_capabilities();
        let mut effects = Vec::new();
        let vectors_db = self.clipboard_vectors_db_path();
        if item.kind == "text" {
            if allow_text_semantic
                && let Some(text) = item.text.as_deref()
                && !text.trim().is_empty()
                && !lumen_domain::clipboard_policy::is_sensitive_expiring_text(text)
            {
                effects.push(HostEffect::IndexClipboardTexts {
                    vectors_db,
                    items: vec![lumen::clipboard_index::ClipboardTextInput {
                        id: item.id.clone(),
                        digest: item.vector_digest(),
                        text: text.to_string(),
                        sensitive: false,
                    }],
                });
            }
        } else if item.kind == "image" {
            if auto_background_ocr
                && item.ocr_text.is_none()
                && let Some(image_path) = item.resolve_ocr_image_path()
            {
                effects.push(HostEffect::RunBackgroundClipboardOcr {
                    clip_id: item.id.clone(),
                    image_path,
                });
            }
            if allow_image_semantic
                && let Some(path) = item.file_path.as_deref().filter(|p| !p.trim().is_empty())
            {
                effects.push(HostEffect::IndexClipboardImages {
                    vectors_db,
                    items: vec![lumen::clipboard_index::ClipboardImageInput {
                        id: item.id.clone(),
                        digest: item.vector_digest(),
                        png_bytes: Vec::new(),
                        image_path: Some(PathBuf::from(path)),
                    }],
                });
            }
        }
        effects
    }

    /// Returns the earliest pending auto-expiry timestamp among unpinned clipboard items.
    pub fn next_clipboard_expiry_ms(&self) -> Option<u64> {
        self.clipboard.next_expiry_ms()
    }

    pub fn set_hotkey_status(&mut self, status: HotKeyStatus) {
        if !status.active
            && let Some(conflict) = status.conflict.as_deref()
        {
            self.record_diagnostic(
                "WARN",
                "hotkey",
                format!("registration failed for {}: {conflict}", status.shortcut),
            );
        }
        self.hotkey_status = status;
    }

    pub fn set_clipboard_hotkey_status(&mut self, status: Option<HotKeyStatus>) {
        if let Some(ref st) = status
            && !st.active
            && let Some(conflict) = st.conflict.as_deref()
        {
            self.record_diagnostic(
                "WARN",
                "clipboard_hotkey",
                format!("registration failed for {}: {conflict}", st.shortcut),
            );
        }
        self.clipboard_hotkey_status = status;
    }

    pub(super) fn app_build_number() -> &'static str {
        option_env!("LUMEN_BUILD_NUMBER").unwrap_or("102")
    }

    pub fn record_diagnostic(&mut self, level: &str, component: &str, message: impl AsRef<str>) {
        let ts_unix = current_unix_ms() / 1_000;
        self.diagnostics.push(ts_unix, level, component, message);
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

    pub fn set_agent_backdrop_active(&mut self, active: bool) {
        self.agent_backdrop_active = active;
    }

    pub fn saved_panel_position(&self, monitor_key: &str) -> Option<(i32, i32)> {
        self.settings
            .saved_panel_positions
            .get(monitor_key)
            .map(|p| (p.x, p.y))
    }

    /// Preserve the drag center across panel states and display topology changes.
    /// Legacy entries migrate in memory, piggybacking on the next normal settings
    /// save. Restoring a position never writes to disk in the hotkey path.
    pub fn restored_panel_rect(
        &mut self,
        monitor_key: &str,
        legacy_key: &str,
        work: (i32, i32, i32, i32),
        dpi: u32,
    ) -> (i32, i32, i32, i32) {
        let logical = self.current_logical_size();
        let (x, y, width, height) = compute_panel_window_rect(work, logical, dpi);
        let positions = &self.settings.saved_panel_positions;
        let key = if positions.contains_key(monitor_key) {
            monitor_key
        } else {
            legacy_key
        };
        let Some(saved) = positions.get(key) else {
            return (x, y, width, height);
        };
        let (left, top) = saved.panel_origin(work, dpi, width);
        let left = left.clamp(work.0, (work.2 - width).max(work.0));
        let top = top.clamp(work.1, (work.3 - height).max(work.1));
        if key != monitor_key || saved.center_x_ppm.is_none() {
            let positions = &mut self.settings_mut().saved_panel_positions;
            positions.remove(key);
            positions.insert(
                monitor_key.to_owned(),
                SavedPanelPosition::from_panel((left, top, width), work, dpi, monitor_key),
            );
        }
        (left, top, width, height)
    }

    pub fn save_panel_position(&mut self, monitor_key: &str, x: i32, y: i32) -> Vec<HostEffect> {
        if monitor_key.trim().is_empty() {
            return Vec::new();
        }
        self.settings_mut()
            .saved_panel_positions
            .insert(monitor_key.to_string(), SavedPanelPosition::legacy(x, y));
        self.persist_settings()
    }

    pub fn save_panel_position_anchor(
        &mut self,
        monitor_key: &str,
        panel: (i32, i32, i32),
        work_area: (i32, i32, i32, i32),
        dpi: u32,
    ) -> Vec<HostEffect> {
        if monitor_key.trim().is_empty() {
            return Vec::new();
        }
        self.settings_mut().saved_panel_positions.insert(
            monitor_key.to_string(),
            SavedPanelPosition::from_panel(panel, work_area, dpi, monitor_key),
        );
        self.persist_settings()
    }

    pub fn clear_panel_position(&mut self, monitor_key: &str) -> Vec<HostEffect> {
        if self
            .settings_mut()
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
        self.settings_mut().hotkey = previous;
        if let Some(conflict) = status.conflict.as_deref() {
            self.record_diagnostic(
                "WARN",
                "hotkey",
                format!("rebind failed ({}): {conflict}", status.shortcut),
            );
        }
        self.hotkey_status = status;
        let mut effects = self.persist_settings();
        effects.push(toast_error(conflict_toast));
        effects.push(self.state_update_effect());
        self.push_settings_snapshot_into(&mut effects);
        effects
    }

    pub fn handle_clipboard_hotkey_rebind_failed(
        &mut self,
        previous: Option<HotKeyConfig>,
        status: Option<HotKeyStatus>,
        conflict_toast: String,
    ) -> Vec<HostEffect> {
        self.settings_mut().clipboard_hotkey = previous;
        if let Some(ref st) = status
            && let Some(conflict) = st.conflict.as_deref()
        {
            self.record_diagnostic(
                "WARN",
                "clipboard_hotkey",
                format!("rebind failed ({}): {conflict}", st.shortcut),
            );
        }
        self.clipboard_hotkey_status = status;
        let mut effects = self.persist_settings();
        effects.push(toast_error(conflict_toast));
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
        self.preview_session.from_explorer = from_explorer;
        if !from_explorer {
            self.preview_session.owner_hwnd = 0;
        }
    }

    pub fn preview_session(&self) -> &PreviewSession {
        &self.preview_session
    }

    pub fn reset_preview_session(&mut self) {
        self.floating_preview_open = false;
        self.floating_preview_state = PreviewUiState::Hidden;
        self.floating_preview_from_explorer = false;
        self.preview_session.reset();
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
        self.open_explorer_quicklook_snapshot(vec![path], 0)
    }

    /// Opens the floating QuickLook window from an ordered Explorer/Desktop selection snapshot.
    /// The initial single-item open permits explicit preview hydration (`allow_cloud_download = true`),
    /// while subsequent Up/Down browsing strictly enforces `allow_cloud_download = false`.
    pub fn open_explorer_quicklook_snapshot(
        &mut self,
        paths: Vec<String>,
        owner_hwnd: isize,
    ) -> Vec<HostEffect> {
        let cleaned: Vec<String> = paths.into_iter().filter(|p| !p.trim().is_empty()).collect();
        let Some(first) = cleaned.first().cloned() else {
            return Vec::new();
        };
        self.preview_sheet_index = 0;
        self.preview_pdf_page = 0;
        self.preview_session.from_explorer = true;
        self.preview_session.owner_hwnd = owner_hwnd;
        self.preview_session.snapshot_paths = cleaned;
        self.preview_session.snapshot_index = 0;
        let effects = self.open_floating_preview_with_options(first, true, true);
        self.preview_session.generation = self.preview_render_gen.load(Ordering::Acquire);
        effects
    }

    /// Navigates within the active floating preview session (`Up`/`Down`), never triggering
    /// cloud downloads during continuous browsing.
    pub fn navigate_floating_preview(&mut self, delta: i32) -> Vec<HostEffect> {
        if !self.floating_preview_open || delta == 0 {
            return Vec::new();
        }
        if self.preview_session.from_explorer {
            let Some(next_path) = self.preview_session.navigate(delta) else {
                return Vec::new();
            };
            self.preview_sheet_index = 0;
            self.preview_pdf_page = 0;
            let effects = self.open_floating_preview_with_debounce(next_path, false, true, 75);
            self.preview_session.generation = self.preview_render_gen.load(Ordering::Acquire);
            return effects;
        }
        self.handle_ui_message(UiToHost::MoveSelection { delta })
    }

    /// Records Quick Switch frecency and session MRU (≤8) strictly after a verified switch receipt.
    pub fn handle_quick_switch_completed(
        &mut self,
        target: &Path,
        is_dir: bool,
        outcome: &SwitchOutcome,
    ) {
        if !outcome.is_switched() {
            return;
        }
        let target_str = target.to_string_lossy();
        self.record_frecency_key(&target_str);
        let dir_path = if is_dir {
            Some(target.to_path_buf())
        } else {
            target
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(Path::to_path_buf)
        };
        if let Some(dir) = dir_path {
            let dir_str = dir.to_string_lossy().into_owned();
            let key = quick_switch_dedupe_key(&dir_str);
            if !key.is_empty() {
                self.quick_switch_mru
                    .retain(|item| quick_switch_dedupe_key(&item.path) != key);
                self.quick_switch_mru.insert(
                    0,
                    QuickSwitchFolder {
                        name: folder_display_name(&dir_str),
                        path: dir_str,
                        pinned: false,
                    },
                );
                self.quick_switch_mru.truncate(MAX_QUICK_SWITCH_MRU);
            }
        }
    }

    pub fn quick_switch_mru(&self) -> &[QuickSwitchFolder] {
        &self.quick_switch_mru
    }

    pub(super) fn floating_preview_update_effect(&self) -> HostEffect {
        HostEffect::SendToUi(HostToUi::FloatingPreviewUpdate {
            state: self.floating_preview_state.clone(),
            dark_mode: self.effective_dark_mode(),
            locale: self.locale.clone(),
            from_explorer: self.floating_preview_from_explorer,
        })
    }

    pub(super) fn floating_preview_path(&self) -> Option<String> {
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

    pub(super) fn t<'a>(&self, zh: &'a str, en: &'a str) -> &'a str {
        crate::i18n::pick(&self.locale, zh, en)
    }

    pub(super) fn next_search_gen(&self) -> u64 {
        self.search_gen.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub(super) fn bump_results_gen(&mut self) -> u64 {
        self.results_gen = self.results_gen.wrapping_add(1).max(1);
        self.results_gen
    }

    pub(super) fn resolve_target_row_index(
        &self,
        index: usize,
        expected_id: Option<&str>,
        results_gen: Option<u64>,
    ) -> Option<usize> {
        if let Some(id) = expected_id {
            if self.results.get(index).is_some_and(|row| row.id == id) {
                return Some(index);
            }
            return self.results.iter().position(|row| row.id == id);
        }
        if let Some(expected_gen) = results_gen
            && expected_gen > 0
            && expected_gen != self.results_gen
        {
            return None;
        }
        (index < self.results.len()).then_some(index)
    }

    pub(super) fn next_preview_render_gen(&self) -> u64 {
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
        tracker.fresh_text(self.settings.selection_enabled, Instant::now(), read_text)
    }

    #[cfg(any(windows, test))]
    pub(super) fn note_clips_pasted(&mut self, ids: &[String], now: u64) {
        if ids.is_empty() {
            return;
        }
        for item in &mut self.clipboard.items {
            if ids.contains(&item.id) {
                item.last_pasted_ms = Some(now);
            }
        }
        self.schedule_clipboard_save();
    }

    pub(super) fn schedule_clipboard_save(&self) {
        self.clipboard_writer.enqueue(
            self.clipboard.path().to_path_buf(),
            self.clipboard.items.clone(),
        );
    }

    pub(super) fn save_clipboard_and_flush(&self) -> Result<()> {
        self.clipboard_writer.save_and_flush(
            self.clipboard.path().to_path_buf(),
            self.clipboard.items.clone(),
        )
    }

    /// Flushes any pending asynchronous clipboard history persistence to disk.
    pub fn flush_clipboard_persistence(&self) -> Result<()> {
        self.clipboard_writer.flush()
    }

    pub fn record_system_clipboard_change(
        &mut self,
        seq: u32,
        sensitive: bool,
        text: Option<String>,
        source_app: Option<String>,
    ) {
        let _ = self.record_system_clipboard_change_with_outcome(seq, sensitive, text, source_app);
    }

    pub fn record_system_clipboard_change_with_outcome(
        &mut self,
        seq: u32,
        sensitive: bool,
        text: Option<String>,
        source_app: Option<String>,
    ) -> crate::clipboard::ClipboardRecordOutcome {
        self.record_system_clipboard_change_with_source_path(seq, sensitive, text, source_app, None)
    }

    pub fn record_system_clipboard_change_with_source_path(
        &mut self,
        seq: u32,
        sensitive: bool,
        text: Option<String>,
        source_app: Option<String>,
        source_app_path: Option<String>,
    ) -> crate::clipboard::ClipboardRecordOutcome {
        if let Ok(mut tracker) = self.clipboard_tracker.lock() {
            tracker.record_system_change(seq, sensitive, Instant::now());
        }
        let now_ms = current_unix_ms();
        let purged = self.clipboard.purge_expired(now_ms);
        if self.settings.clipboard_enabled
            && !sensitive
            && let Some(raw) = text
            && !raw.trim().is_empty()
        {
            let ttl_secs = self.settings.clipboard_sensitive_ttl_secs;
            let outcome = self.clipboard.record_text_with_source_path(
                &raw,
                now_ms,
                source_app,
                source_app_path,
                ttl_secs,
            );
            if outcome.did_mutate() || purged > 0 {
                self.schedule_clipboard_save();
                self.prune_clipboard_vectors_to_live();
            }
            return outcome;
        }
        if purged > 0 {
            self.schedule_clipboard_save();
            self.prune_clipboard_vectors_to_live();
        }
        crate::clipboard::ClipboardRecordOutcome::Skipped
    }

    pub fn record_system_clipboard_image(
        &mut self,
        seq: u32,
        sensitive: bool,
        png_bytes: Vec<u8>,
        thumbnail_data_uri: Option<String>,
        source_app: Option<String>,
    ) {
        let _ = self.record_system_clipboard_image_with_outcome(
            seq,
            sensitive,
            png_bytes,
            thumbnail_data_uri,
            source_app,
        );
    }

    pub fn record_system_clipboard_image_with_outcome(
        &mut self,
        seq: u32,
        sensitive: bool,
        png_bytes: Vec<u8>,
        thumbnail_data_uri: Option<String>,
        source_app: Option<String>,
    ) -> crate::clipboard::ClipboardRecordOutcome {
        self.record_system_clipboard_image_with_source_path(
            seq,
            sensitive,
            png_bytes,
            thumbnail_data_uri,
            source_app,
            None,
        )
    }

    pub fn record_system_clipboard_image_with_source_path(
        &mut self,
        seq: u32,
        sensitive: bool,
        png_bytes: Vec<u8>,
        thumbnail_data_uri: Option<String>,
        source_app: Option<String>,
        source_app_path: Option<String>,
    ) -> crate::clipboard::ClipboardRecordOutcome {
        if let Ok(mut tracker) = self.clipboard_tracker.lock() {
            tracker.record_system_change(seq, sensitive, Instant::now());
        }
        let now_ms = current_unix_ms();
        let purged = self.clipboard.purge_expired(now_ms);
        if self.settings.clipboard_enabled && !sensitive && !png_bytes.is_empty() {
            let outcome = self.clipboard.record_image_with_source_path(
                &png_bytes,
                thumbnail_data_uri,
                source_app,
                source_app_path,
                now_ms,
            );
            if outcome.did_mutate() || purged > 0 {
                self.schedule_clipboard_save();
                self.prune_clipboard_vectors_to_live();
            }
            return outcome;
        }
        if purged > 0 {
            self.schedule_clipboard_save();
            self.prune_clipboard_vectors_to_live();
        }
        crate::clipboard::ClipboardRecordOutcome::Skipped
    }

    pub fn record_system_clipboard_files(
        &mut self,
        seq: u32,
        sensitive: bool,
        paths: Vec<String>,
        source_app: Option<String>,
    ) {
        let _ = self.record_system_clipboard_files_with_outcome(seq, sensitive, paths, source_app);
    }

    pub fn record_system_clipboard_files_with_outcome(
        &mut self,
        seq: u32,
        sensitive: bool,
        paths: Vec<String>,
        source_app: Option<String>,
    ) -> crate::clipboard::ClipboardRecordOutcome {
        self.record_system_clipboard_files_with_source_path(seq, sensitive, paths, source_app, None)
    }

    pub fn record_system_clipboard_files_with_source_path(
        &mut self,
        seq: u32,
        sensitive: bool,
        paths: Vec<String>,
        source_app: Option<String>,
        source_app_path: Option<String>,
    ) -> crate::clipboard::ClipboardRecordOutcome {
        if let Ok(mut tracker) = self.clipboard_tracker.lock() {
            tracker.record_system_change(seq, sensitive, Instant::now());
        }
        let now_ms = current_unix_ms();
        let purged = self.clipboard.purge_expired(now_ms);
        if self.settings.clipboard_enabled && !sensitive && !paths.is_empty() {
            let outcome = self.clipboard.record_files_with_source_path(
                paths,
                source_app,
                source_app_path,
                now_ms,
            );
            if outcome.did_mutate() || purged > 0 {
                self.schedule_clipboard_save();
                self.prune_clipboard_vectors_to_live();
            }
            return outcome;
        }
        if purged > 0 {
            self.schedule_clipboard_save();
            self.prune_clipboard_vectors_to_live();
        }
        crate::clipboard::ClipboardRecordOutcome::Skipped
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

    pub(super) fn sync_engine_embedding_config(&self) {
        self.engine.set_embedding_config(EmbeddingRuntimeConfig {
            enabled: self.settings.gemma_semantic_enabled,
            backend: self.settings.embedding_backend.clone(),
            local_openai_url: self.settings.local_openai_url.clone(),
            local_openai_model: self.settings.local_openai_model.clone(),
            allow_lan_http: self.settings.allow_lan_http,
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

    /// Instant (<1ms) panel show preparation: snapshots `foreground_hwnd`, bumps monotonic
    /// `show_generation`, and skips synchronous UIA / Explorer / File Dialog COM probes so
    /// `ShowWindow` and search-box focus happen immediately. Background probe results are merged
    /// via [`Self::apply_async_show_probe`].
    pub fn prepare_for_instant_show(
        &mut self,
        foreground_hwnd: isize,
        immediate_context: Option<CapturedContext>,
    ) -> (u64, Vec<HostEffect>) {
        self.show_generation = self.show_generation.wrapping_add(1).max(1);
        self.context_stripped_in_show = false;
        self.dialog_dismissed_in_show = false;
        self.cold_selection_retried_in_show = false;
        self.recent_files_pending_in_show = false;
        self.quick_tour_open = false;
        let _ = self.sweep_expired_clipboard_items(current_unix_ms());
        self.last_foreground_hwnd = foreground_hwnd;
        self.captured_context = immediate_context.map(Arc::new);
        self.ai_card_open = false;
        self.script_card_open = false;
        self.active_dialog = None;
        self.context_menu_dialog = None;
        self.quick_switch_folders.clear();
        self.refresh_results_with_options(false, true);
        self.pending_force_query_sync.store(true, Ordering::Release);
        // `show_panel()` calls `reposition_and_resize_main()` before `execute_effects()`,
        // so emitting `ResizePanel` here would trigger a duplicate synchronous `SetWindowPos`.
        (self.show_generation, vec![self.state_update_effect()])
    }

    /// Prepares the launcher panel to open directly in Clipboard History mode (`"clip "`),
    /// clearing transient overlays/cards and forcing query sync so the input focuses ready to filter.
    pub fn prepare_for_clipboard_show(&mut self, foreground_hwnd: isize) -> (u64, Vec<HostEffect>) {
        self.show_generation = self.show_generation.wrapping_add(1).max(1);
        self.context_stripped_in_show = false;
        self.dialog_dismissed_in_show = false;
        self.cold_selection_retried_in_show = false;
        self.recent_files_pending_in_show = false;
        self.quick_tour_open = false;
        let _ = self.sweep_expired_clipboard_items(current_unix_ms());
        self.last_foreground_hwnd = foreground_hwnd;
        self.captured_context = None;
        self.ai_card_open = false;
        self.script_card_open = false;
        self.script_arg_prompt_open = false;
        self.overlay = OverlayState::None;
        self.context_items.clear();
        self.context_menu_dialog = None;
        self.preview_state = PreviewUiState::Hidden;
        self.active_dialog = None;
        self.quick_switch_folders.clear();
        self.query.clear();
        self.scope_stack.clear();
        self.mode = Some("clipboard".to_string());
        self.file_sort = lumen_domain::SearchSort::Relevance;
        self.file_sort_menu_open = false;
        self.reset_clipboard_search_state();
        self.selected_index = 0;
        self.reset_image_search_pagination();
        self.refresh_results_with_options(false, true);
        self.pending_force_query_sync.store(true, Ordering::Release);
        let backfill = self.build_schedule_clipboard_backfill_effect();
        let mut effects = vec![self.state_update_effect()];
        if let Some(effect) = backfill {
            effects.push(effect);
        }
        (self.show_generation, effects)
    }

    /// Handles a standalone global Clipboard History hotkey trigger:
    /// hides the panel if already visible in clipboard mode; otherwise opens/switches to clipboard mode.
    pub fn toggle_clipboard_hotkey(
        &mut self,
        panel_visible: bool,
        foreground_hwnd: isize,
    ) -> Vec<HostEffect> {
        if panel_visible && self.is_clipboard_panel_mode() {
            return vec![HostEffect::HidePanel];
        }
        let target_hwnd = if panel_visible && self.last_foreground_hwnd != 0 {
            self.last_foreground_hwnd
        } else {
            foreground_hwnd
        };
        let (_, mut effects) = self.prepare_for_clipboard_show(target_hwnd);
        effects.push(HostEffect::ResizePanel);
        effects
    }

    pub fn recent_files_pending_in_show(&self) -> bool {
        self.recent_files_pending_in_show
    }

    /// Merges asynchronous foreground selection / Explorer / Quick Switch probe results for
    /// `generation`, discarding stale results if the panel was hidden or re-opened since.
    pub fn apply_async_show_probe(
        &mut self,
        generation: u64,
        captured_context: Option<CapturedContext>,
        active_dialog: Option<DialogContext>,
        explorer_folders: Vec<QuickSwitchFolder>,
        recent_files: Option<Vec<lumen::Hit>>,
    ) -> Vec<HostEffect> {
        if generation != self.show_generation {
            return Vec::new();
        }
        let mut changed = false;
        if !self.context_stripped_in_show
            && let Some(ctx) = captured_context
            && self.captured_context.as_deref() != Some(&ctx)
        {
            self.captured_context = Some(Arc::new(ctx));
            changed = true;
        }
        if !self.dialog_dismissed_in_show && active_dialog.is_some() {
            if let Some(clip_dir) = self
                .captured_context
                .as_deref()
                .and_then(|ctx| ctx.text_payload())
                .and_then(safe_clipboard_folder_candidate)
            {
                self.quick_switch_clipboard_dir = Some(clip_dir);
            }
            let merged = merge_quick_switch_folders_with_mru(
                &self.settings.quick_switch_folders,
                explorer_folders,
                &self.quick_switch_mru,
                self.quick_switch_clipboard_dir.as_ref(),
            );
            if self.active_dialog != active_dialog || self.quick_switch_folders != merged {
                self.active_dialog = active_dialog;
                self.quick_switch_folders = merged;
                changed = true;
            }
        }
        let apply_recent = recent_files.as_deref().filter(|hits| {
            !hits.is_empty()
                && self.settings.show_recent_files
                && self.active_dialog.is_none()
                && self.query.trim().is_empty()
                && self.scope_stack.is_empty()
        });
        if apply_recent.is_some() {
            changed = true;
        }
        if !changed {
            return Vec::new();
        }
        self.refresh_results_with_recent(false, true, apply_recent);
        vec![self.state_update_effect(), HostEffect::ResizePanel]
    }

    /// Applies an on-demand cold-wake selection retry triggered by an explicit selection action
    /// (e.g., translate / Ask AI with empty prompt) when the passive fast probe returned empty.
    pub fn apply_cold_selection_retry_for_ai(
        &mut self,
        generation: u64,
        captured_context: Option<CapturedContext>,
        mode: String,
        text: String,
        target_lang: Option<String>,
    ) -> Vec<HostEffect> {
        if generation != self.show_generation {
            return Vec::new();
        }
        self.cold_selection_retried_in_show = true;
        if !self.context_stripped_in_show && captured_context.is_some() {
            self.captured_context = captured_context.map(Arc::new);
            self.refresh_results();
        }
        let mut effects = self.handle_run_ai_prompt(mode, text, target_lang);
        if self.captured_context.is_some() {
            effects.insert(0, self.state_update_effect());
        }
        effects
    }

    /// Captures foreground dialog, selection/clipboard context, and prepares the panel to show.
    pub fn prepare_for_show_with_context(
        &mut self,
        foreground_hwnd: isize,
        captured_context: Option<CapturedContext>,
    ) -> Vec<HostEffect> {
        self.show_generation = self.show_generation.wrapping_add(1).max(1);
        self.context_stripped_in_show = false;
        self.dialog_dismissed_in_show = false;
        self.cold_selection_retried_in_show = false;
        self.quick_tour_open = false;
        let _ = self.sweep_expired_clipboard_items(current_unix_ms());
        self.last_foreground_hwnd = foreground_hwnd;
        self.captured_context = captured_context.map(Arc::new);
        self.ai_card_open = false;
        self.script_card_open = false;

        self.context_menu_dialog = None;
        self.active_dialog = self.dialog_adapter.active_dialog_for_hwnd(foreground_hwnd);
        self.quick_switch_clipboard_dir = self
            .captured_context
            .as_deref()
            .and_then(|ctx| ctx.text_payload())
            .and_then(safe_clipboard_folder_candidate);
        self.quick_switch_folders = if self.active_dialog.is_some() {
            let explorer = {
                let adapter_folders = self.dialog_adapter.open_explorer_folders();
                if adapter_folders.is_empty() {
                    open_explorer_folders()
                } else {
                    adapter_folders
                }
            };
            merge_quick_switch_folders_with_mru(
                &self.settings.quick_switch_folders,
                explorer,
                &self.quick_switch_mru,
                self.quick_switch_clipboard_dir.as_ref(),
            )
        } else {
            Vec::new()
        };
        self.refresh_results();
        self.pending_force_query_sync.store(true, Ordering::Release);
        vec![self.state_update_effect(), HostEffect::ResizePanel]
    }

    pub fn open_clipboard_history(&mut self) -> Vec<HostEffect> {
        self.dismiss_transient_state();
        let _ = self.sweep_expired_clipboard_items(current_unix_ms());
        self.mode = Some("clipboard".into());
        self.reset_clipboard_search_state();
        self.refresh_results();
        self.pending_force_query_sync.store(true, Ordering::Release);
        let backfill = self.build_schedule_clipboard_backfill_effect();
        let mut effects = vec![self.state_update_effect(), HostEffect::ResizePanel];
        if let Some(effect) = backfill {
            effects.push(effect);
        }
        effects
    }

    pub fn is_clipboard_panel_mode(&self) -> bool {
        self.active_dialog.is_none()
            && (self.mode.as_deref() == Some("clipboard")
                || (self.scope_stack.is_empty() && clipboard_command_tail(&self.query).is_some()))
    }

    pub fn should_show_onboarding(&self) -> bool {
        (!self.settings.onboarding_completed || self.quick_tour_open)
            && self.active_dialog.is_none()
            && self.query.trim().is_empty()
            && self.scope_stack.is_empty()
            && !self.file_sort.is_explicit()
            && !self.ai_card_open
            && !self.script_card_open
            && !self.script_arg_prompt_open
            && !self.is_clipboard_panel_mode()
            && self.captured_context.is_none()
            && matches!(self.overlay, OverlayState::None)
    }

    /// Computes logical `(width, height)` for the current launcher panel state.
    pub fn current_logical_size(&self) -> (i32, i32) {
        let metrics = self.settings.panel_layout_metrics();
        let has_banner = self.file_dialog_banner().is_some();
        let empty_query = self.query.trim().is_empty()
            && self.scope_stack.is_empty()
            && !self.file_sort.is_explicit();
        let (mut w, mut h) = PanelGeometry::compute_size_with_metrics(
            &self.results,
            &self.overlay,
            has_banner,
            empty_query,
            &metrics,
        );
        if !empty_query
            && self.results.is_empty()
            && self.search_diagnostic.is_some()
            && matches!(self.overlay, OverlayState::None)
        {
            h += metrics.diagnostic_empty_height - metrics.empty_height;
        }
        let migration_banner_h = if self.settings.clipboard_migration_pending {
            40
        } else {
            0
        };
        let fayt_banner_h = if self.fayt_unindexed_folder.is_some() {
            32
        } else {
            0
        };
        let shell_chrome = metrics.header_height
            + metrics.footer_height
            + if has_banner { metrics.banner_height } else { 0 }
            + migration_banner_h
            + fayt_banner_h;
        h += migration_banner_h + fayt_banner_h;
        let showing_context_quick_actions = self.captured_context.is_some()
            && empty_query
            && !self.ai_card_open
            && !self.script_card_open
            && !self.script_arg_prompt_open
            && !self.is_clipboard_panel_mode()
            && matches!(self.overlay, OverlayState::None);
        if self.captured_context.is_some() {
            h += 32;
        }
        if showing_context_quick_actions {
            h += 38;
        }
        if self.should_show_onboarding() {
            if self.quick_tour_open {
                w = w.max(840);
                h = h.max(shell_chrome + 476);
            } else {
                h = h.max(shell_chrome + 268);
            }
        }
        let showing_search_filter_hints = !empty_query
            && !self.ai_card_open
            && !self.script_card_open
            && !self.is_clipboard_panel_mode()
            && crate::search::has_query_filter_hints(&self.query);
        let showing_clipboard_filter_hints = self.is_clipboard_panel_mode()
            && !self.ai_card_open
            && !self.script_card_open
            && !self.script_arg_prompt_open
            && matches!(self.overlay, OverlayState::None)
            && !lumen_domain::clipboard_search::suggest_clipboard_filter_hints(
                &self.query,
                &self.clipboard.recent_source_apps(8),
                self.is_zh(),
            )
            .is_empty();
        let filter_hints_h = if showing_search_filter_hints || showing_clipboard_filter_hints {
            32
        } else {
            0
        };
        h += filter_hints_h;
        let showing_pinned_snippets = empty_query
            && self.active_dialog.is_none()
            && !self.ai_card_open
            && !self.script_card_open
            && !self.snippets.pinned_views().is_empty();
        if showing_pinned_snippets {
            h += 36;
        }
        if self.is_clipboard_panel_mode()
            && !self.ai_card_open
            && !self.script_card_open
            && !self.script_arg_prompt_open
            && matches!(self.overlay, OverlayState::None)
        {
            let ctx_h = if self.captured_context.is_some() {
                32
            } else {
                0
            };
            const CLIPBOARD_FILTER_BAR_H: i32 = 32;
            if !self.results.is_empty() {
                w = w.max(metrics.clipboard_width);
                let cb_min_h = shell_chrome
                    + ctx_h
                    + CLIPBOARD_FILTER_BAR_H
                    + filter_hints_h
                    + metrics.clipboard_body_height;
                h = h.max(cb_min_h);
            } else {
                let cb_empty_min_h = shell_chrome
                    + ctx_h
                    + CLIPBOARD_FILTER_BAR_H
                    + filter_hints_h
                    + metrics.empty_height;
                h = h.max(cb_empty_min_h);
            }
        }
        if self.script_arg_prompt_open {
            h = h.max(
                shell_chrome
                    + if self.captured_context.is_some() {
                        32
                    } else {
                        0
                    }
                    + 180,
            );
        }
        if self.ai_card_open || self.script_card_open {
            let card_min_h = shell_chrome
                + if self.captured_context.is_some() {
                    32
                } else {
                    0
                }
                + 300;
            h = h.max(card_min_h);
        }
        if self.file_sort_menu_open
            && !self.ai_card_open
            && !self.script_card_open
            && !self.script_arg_prompt_open
            && !self.is_clipboard_panel_mode()
            && matches!(self.overlay, OverlayState::None)
        {
            h = h.max(shell_chrome + 156);
        }
        (w, h)
    }

    pub(super) fn resolve_clipboard_source_app_icon(
        &self,
        source_app: Option<&str>,
        source_app_path: Option<&str>,
    ) -> Option<String> {
        let trimmed_path = source_app_path.map(str::trim).filter(|p| !p.is_empty());
        let app_name = source_app.map(str::trim).filter(|s| !s.is_empty());

        // 1. Prefer Start Menu / AppCatalog icon first (gives crisp UWP/MSIX icons for
        // `WindowsApps\...\*.exe` instead of a generic blank executable glyph).
        if let Some(exe_path) = trimmed_path {
            let target_lower = exe_path.to_ascii_lowercase();
            if let Some(entry) = self
                .apps
                .entries()
                .iter()
                .find(|e| e.launch_path.to_string_lossy().to_ascii_lowercase() == target_lower)
                && let Some(url) = self.apps.icon_url_for(entry, &self.preview_registry)
            {
                return Some(url);
            }
            if target_lower.contains("\\windowsapps\\")
                && let Some(name) = app_name
            {
                let name_lower = name.to_ascii_lowercase();
                if let Some(entry) = self.apps.entries().iter().find(|e| {
                    e.name.eq_ignore_ascii_case(name)
                        || e.launch_path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .is_some_and(|stem| stem.to_ascii_lowercase() == name_lower)
                }) && let Some(url) = self.apps.icon_url_for(entry, &self.preview_registry)
                {
                    return Some(url);
                }
            }
            if let Some(url) =
                self.file_icons
                    .icon_url_for_path(exe_path, false, false, &self.preview_registry)
            {
                return Some(url);
            }
        }
        let app_name = app_name?;
        let target_lower = app_name.to_ascii_lowercase();
        if let Some(entry) = self.apps.entries().iter().find(|e| {
            e.name.eq_ignore_ascii_case(app_name)
                || e.launch_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|stem| stem.to_ascii_lowercase() == target_lower)
        }) {
            if let Some(url) = self.apps.icon_url_for(entry, &self.preview_registry) {
                return Some(url);
            }
            let lp = entry.launch_path.to_string_lossy();
            if !lp.is_empty() {
                return self.file_icons.icon_url_for_path(
                    &lp,
                    false,
                    false,
                    &self.preview_registry,
                );
            }
        }
        None
    }

    pub(super) fn enrich_clipboard_view_image_url(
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
            && reg.has_entry_or_resident_file(&token)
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
        // Register the validated local resident file path reference only (zero eager fs::read on
        // the Win32 main UI thread); WebView2 streams bytes on demand when `/res/cb-{id}` loads.
        if let Ok(mut reg) = self.preview_registry.lock() {
            reg.register_resident_file(
                token,
                mime.to_string(),
                path_candidate,
                MAX_IMAGE_PNG_BYTES,
            );
            view.image_data_uri = Some(url);
            true
        } else {
            false
        }
    }

    fn resolve_panel_mode_and_clipboard_items(&self) -> ResolvedPanelClipboardState {
        let clipboard_tail = self.clipboard_query_tail();
        let panel_mode = if self.active_dialog.is_some() {
            "quick_switch"
        } else if clipboard_tail.is_some() {
            "clipboard"
        } else {
            "search"
        };
        let (
            mut clipboard_items,
            clipboard_filter,
            clipboard_explicit_filter,
            clipboard_sort,
            clipboard_explicit_sort,
        ) = if panel_mode == "clipboard" {
            let (effective, views) = self.compute_clipboard_views(clipboard_tail.unwrap_or(""));
            (
                views,
                Some(crate::clipboard::clipboard_kind_filter_as_str(effective.filter).to_string()),
                effective
                    .explicit_filter
                    .map(|f| crate::clipboard::clipboard_kind_filter_as_str(f).to_string()),
                effective.sort,
                effective.explicit_sort,
            )
        } else {
            (
                Vec::new(),
                None,
                None,
                lumen_domain::SearchSort::Relevance,
                None,
            )
        };
        if !clipboard_items.is_empty() {
            let len = clipboard_items.len();
            let selected = self.selected_index.min(len.saturating_sub(1));
            let stored_paths: std::collections::HashMap<&str, &str> = self
                .clipboard
                .items
                .iter()
                .filter_map(|stored| {
                    stored
                        .source_app_path
                        .as_deref()
                        .map(|p| (stored.id.as_str(), p))
                })
                .collect();
            // Deduplicate icon resolution across distinct (source_app, source_app_path) pairs so
            // all virtual-scrolled clipboard items (including idx >= 12) get source app icons in O(unique apps).
            let mut resolved_icons: std::collections::HashMap<
                (Option<String>, Option<String>),
                Option<String>,
            > = std::collections::HashMap::new();
            for (idx, item) in clipboard_items.iter_mut().enumerate() {
                let near_head = idx < 12;
                let near_sel = idx.abs_diff(selected) <= 4;
                if (near_head || near_sel) && matches!(item.kind.as_str(), "image" | "files") {
                    self.enrich_clipboard_view_image_url(item);
                }
                let stored_path = stored_paths.get(item.id.as_str()).copied();
                let key = (
                    item.source_app.as_deref().map(str::to_ascii_lowercase),
                    stored_path.map(str::to_ascii_lowercase),
                );
                let icon = resolved_icons
                    .entry(key)
                    .or_insert_with(|| {
                        self.resolve_clipboard_source_app_icon(
                            item.source_app.as_deref(),
                            stored_path,
                        )
                    })
                    .clone();
                item.source_app_icon = icon;
            }
        }
        ResolvedPanelClipboardState {
            panel_mode,
            clipboard_items,
            clipboard_filter,
            clipboard_explicit_filter,
            clipboard_sort,
            clipboard_explicit_sort,
        }
    }

    fn clone_results_with_virtual_icons(&self) -> Vec<ResultRow> {
        let mut results = self.results.clone();
        if let Ok(mut reg) = self.preview_registry.lock() {
            for row in &mut results {
                if row.id == "hint:shortcuts" {
                    row.subtitle = self.settings.format_shortcuts_legend(self.is_zh());
                }
                if let Some(uri) = row.icon_data_uri.as_deref()
                    && uri.starts_with("data:image/png;base64,")
                    && let Some(url) = reg.register_icon_data_uri(&row.id, uri)
                {
                    row.icon_data_uri = Some(url);
                }
            }
        }
        results
    }

    /// Lightweight hot-path message emitted on keystroke searches and Lane 2 results arrival,
    /// avoiding cloning `captured_context` (up to 16 KiB) and `pinned_snippets` twice per keystroke.
    pub fn results_update_message(&self) -> HostToUi {
        self.results_update_message_with_sync(false)
    }

    pub(super) fn results_update_message_with_sync(&self, force_query_sync: bool) -> HostToUi {
        let preserve_scroll = if force_query_sync {
            self.pending_preserve_scroll.set(false);
            false
        } else {
            self.pending_preserve_scroll.replace(false)
        };
        let ResolvedPanelClipboardState {
            panel_mode,
            clipboard_items,
            clipboard_filter,
            clipboard_explicit_filter,
            clipboard_sort,
            clipboard_explicit_sort,
        } = self.resolve_panel_mode_and_clipboard_items();
        let file_sort = self.effective_file_sort();
        let (clipboard_recent_apps, clipboard_indexing_status) = if panel_mode == "clipboard" {
            (
                self.clipboard.recent_source_apps(8),
                self.clipboard_indexing_status_text(),
            )
        } else {
            (Vec::new(), None)
        };
        let results = self.clone_results_with_virtual_icons();
        HostToUi::ResultsUpdate {
            query: self.query.clone(),
            scope_stack: self.scope_stack.clone(),
            results,
            selected_index: self.selected_index,
            panel_mode: panel_mode.to_string(),
            show_onboarding: self.should_show_onboarding(),
            clipboard_items,
            clipboard_filter,
            clipboard_explicit_filter,
            clipboard_recent_apps,
            clipboard_indexing_status,
            file_sort,
            clipboard_sort,
            clipboard_explicit_sort,
            query_gen: self.client_query_gen,
            results_gen: self.results_gen,
            force_query_sync,
            search_diagnostic: self.search_diagnostic.clone(),
            has_more_images: self.has_more_images,
            preserve_scroll,
            fayt_unindexed_folder: self.fayt_unindexed_folder.clone(),
        }
    }

    pub(super) fn results_update_effect(&self) -> HostEffect {
        HostEffect::SendToUi(self.results_update_message())
    }

    pub(super) fn results_update_effect_with_sync(&self, force_query_sync: bool) -> HostEffect {
        HostEffect::SendToUi(self.results_update_message_with_sync(force_query_sync))
    }

    pub fn state_update_message(&self) -> HostToUi {
        let force_query_sync = self.pending_force_query_sync.swap(false, Ordering::AcqRel);
        let preserve_scroll = if force_query_sync {
            self.pending_preserve_scroll.set(false);
            false
        } else {
            self.pending_preserve_scroll.replace(false)
        };
        let wake_id = self.pending_wake_id.take();
        let ResolvedPanelClipboardState {
            panel_mode,
            clipboard_items,
            clipboard_filter,
            clipboard_explicit_filter,
            clipboard_sort,
            clipboard_explicit_sort,
        } = self.resolve_panel_mode_and_clipboard_items();
        let file_sort = self.effective_file_sort();
        let (clipboard_recent_apps, clipboard_indexing_status) = if panel_mode == "clipboard" {
            (
                self.clipboard.recent_source_apps(8),
                self.clipboard_indexing_status_text(),
            )
        } else {
            (Vec::new(), None)
        };
        let is_zh = self.is_zh();
        let results = self.clone_results_with_virtual_icons();
        HostToUi::StateUpdate {
            query: self.query.clone(),
            scope_stack: self.scope_stack.clone(),
            results,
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
            clipboard_filter,
            clipboard_explicit_filter,
            clipboard_recent_apps,
            clipboard_indexing_status,
            file_sort,
            clipboard_sort,
            clipboard_explicit_sort,
            clipboard_migration_pending: self.settings.clipboard_migration_pending,
            skip_clip_delete_confirmation: self.settings.skip_clip_delete_confirmation,
            backdrop_active: self.backdrop_active,
            show_onboarding: self.should_show_onboarding(),
            query_gen: self.client_query_gen,
            results_gen: self.results_gen,
            force_query_sync,
            search_diagnostic: self.search_diagnostic.clone(),
            keybindings: self.settings.resolved_keybindings(),
            wake_id,
            has_more_images: self.has_more_images,
            preserve_scroll,
            panel_layout: self.settings.panel_layout_metrics(),
            fayt_unindexed_folder: self.fayt_unindexed_folder.clone(),
        }
    }

    /// Marks the prewarmed hidden WebView2 DOM ready without running `refresh_results()`
    /// or emitting IPC. The next real show forces a fresh state sync.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(super) fn mark_main_dom_ready_hidden(&mut self) {
        self.main_dom_ready = true;
        self.client_query_gen = 0;
        self.pending_force_query_sync.store(true, Ordering::Release);
    }

    #[allow(dead_code)]
    pub(super) fn is_main_dom_ready(&self) -> bool {
        self.main_dom_ready
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub(super) fn set_pending_wake_id(&self, wake_id: Option<u64>) {
        self.pending_wake_id.set(wake_id);
    }

    #[allow(dead_code)]
    pub(super) fn wake_telemetry(&self) -> &crate::webview::WakeTelemetry {
        &self.wake_telemetry
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub(super) fn wake_telemetry_mut(&mut self) -> &mut crate::webview::WakeTelemetry {
        &mut self.wake_telemetry
    }

    pub(super) fn gemma_home_dir(&self) -> PathBuf {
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
            model_size_bytes: gemma_home.model_size_bytes.unwrap_or(0),
            projector_size_bytes: gemma_home.projector_size_bytes.unwrap_or(0),
            runtime_size_bytes: gemma_home.runtime_size_bytes,
            semantic_chunks,
            image_vectors,
            downloading: self.gemma_downloading,
            uninstalling: self.gemma_uninstalling,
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
            telemetry: self
                .engine
                .volume_telemetry()
                .iter()
                .map(volume_telemetry_to_view)
                .collect(),
        };

        let resolved_keybindings = self.settings.resolved_keybindings();
        let own_tiling_globals: Vec<HotKeyConfig> = self
            .settings
            .tiling_hotkeys
            .configured_entries()
            .into_iter()
            .map(|(_, cfg)| cfg)
            .collect();
        let keybinding_external_conflicts = probe_external_keybinding_conflicts_with_extra(
            &resolved_keybindings,
            self.settings.hotkey,
            self.settings.clipboard_hotkey,
            &own_tiling_globals,
        );
        let tiling_hotkey_statuses = lumen_domain::window_layout::TilingHotkeyAction::ALL
            .into_iter()
            .filter_map(|action| {
                self.tiling_hotkey_statuses
                    .get(&action)
                    .map(|st| (action.as_str().to_string(), HotKeyStatusView::from(st)))
            })
            .collect();
        SettingsSnapshot {
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            app_build: Self::app_build_number().to_string(),
            theme_mode: self.settings.theme_mode.clone(),
            dark_mode: self.effective_dark_mode(),
            locale: self.settings.locale.clone(),
            launch_at_login: get_launch_at_login(),
            default_file_action: self.settings.default_file_action,
            hotkey_status: Some(HotKeyStatusView::from(&self.hotkey_status)),
            clipboard_hotkey_status: self
                .clipboard_hotkey_status
                .as_ref()
                .map(HotKeyStatusView::from),
            tiling_hotkey_statuses,
            hotkey_modifiers: self.settings.hotkey.modifiers,
            hotkey_vk: self.settings.hotkey.vk,
            hotkey_double_tap: self
                .settings
                .hotkey
                .double_tap
                .map(|m| m.canonical_windows().to_string()),
            hotkey_recording: self.hotkey_recording,
            folder_aliases: self
                .settings
                .folder_aliases
                .iter()
                .map(|(k, v)| (k.clone(), v.to_string_lossy().into_owned()))
                .collect(),
            quick_switch_folders: self.settings.quick_switch_folders.clone(),
            clipboard_enabled: self.settings.clipboard_enabled,
            clipboard_migration_pending: self.settings.clipboard_migration_pending,
            skip_clip_delete_confirmation: self.settings.skip_clip_delete_confirmation,
            clipboard_feedback_sound: self.settings.clipboard_feedback_sound,
            clipboard_feedback_hud: self.settings.clipboard_feedback_hud,
            clipboard_limit: self.settings.clipboard_limit,
            clipboard_sensitive_ttl_secs: self.settings.clipboard_sensitive_ttl_secs,
            clipboard_ignored_apps: self.settings.clipboard_ignored_apps.clone(),
            clipboard_items: self.clipboard.items.iter().map(|i| i.to_view()).collect(),
            selection_enabled: self.settings.selection_enabled,
            bookmarks_enabled: self.settings.bookmarks_enabled,
            browser_tabs_blend_enabled: self.settings.browser_tabs_blend_enabled,
            currency_auto_refresh: self.settings.currency_auto_refresh,
            currency_updated_at: self.currency_store.updated_at(),
            explorer_quicklook_enabled: self.settings.explorer_quicklook_enabled,
            explorer_fayt_enabled: self.settings.explorer_fayt_enabled,
            panel_layout: self.settings.panel_layout_metrics(),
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
            translation_style: self.settings.translation_style,
            translation_custom_prompt: self.settings.translation_custom_prompt.clone(),
            web_search_enabled: self.settings.web_search_enabled,
            web_search_provider: self.settings.web_search_provider.clone(),
            web_search_base_url: self.settings.web_search_base_url.clone(),
            web_search_allow_fetch: self.settings.web_search_allow_fetch,
            has_web_search_api_key: self
                .secrets
                .has_secret(crate::settings::WEB_SEARCH_SECRET_KEY),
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
            file_indexing_enabled: self.settings.file_indexing_enabled,
            gemma_semantic_enabled: self.settings.gemma_semantic_enabled,
            embedding_backend: self.settings.embedding_backend.clone(),
            local_openai_url: self.settings.local_openai_url.clone(),
            local_openai_model: self.settings.local_openai_model.clone(),
            allow_lan_http: self.settings.allow_lan_http,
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
            keybindings: resolved_keybindings,
            keybinding_conflict: self.pending_keybinding_conflict.clone(),
            keybinding_external_conflicts,
            settings_catalog: Some(lumen_domain::settings_catalog::snapshot_for_platform(
                lumen_domain::keybindings::Platform::Windows,
            )),
        }
    }

    pub(super) fn state_update_effect(&self) -> HostEffect {
        HostEffect::SendToUi(self.state_update_message())
    }

    pub(super) fn settings_snapshot_effect(&self) -> HostEffect {
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(Box::new(
            self.settings_snapshot(),
        )))
    }

    pub(super) fn push_settings_snapshot_into(&self, effects: &mut Vec<HostEffect>) {
        if self.settings_window_visible {
            effects.push(self.settings_snapshot_effect());
        }
    }

    pub(super) fn file_dialog_banner(&self) -> Option<FileDialogBanner> {
        self.active_dialog.as_ref().map(|dialog| FileDialogBanner {
            app_name: dialog.app_name.clone(),
            kind: match dialog.kind {
                DialogKind::Open => "open".to_string(),
                DialogKind::Save => "save".to_string(),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::smoke::{SmokeMockDialog, create_smoke_temp_dir};
    use super::*;
    use crate::protocol::{ResultKind, ResultRow, SearchDiagnostic, SearchDiagnosticKind};

    #[test]
    fn current_logical_size_allocates_empty_and_diagnostic_empty_heights() {
        let temp = create_smoke_temp_dir().unwrap();
        let db = temp.0.join("state-empty-size.sqlite");
        let engine = EngineHandle::open(&db).unwrap();
        let settings = WinSettings {
            onboarding_completed: true,
            ..WinSettings::default()
        };
        let mut core = HostCore::new(
            engine,
            AppCatalog::default(),
            settings,
            temp.0.join("settings.json"),
            Box::new(SmokeMockDialog::default()),
            true,
            "en-US".to_string(),
        );

        let shell = PanelGeometry::HEADER_HEIGHT + PanelGeometry::FOOTER_HEIGHT;

        // 1. Empty query + no rows -> compact idle bar.
        assert_eq!(
            core.current_logical_size(),
            (PanelGeometry::DEFAULT_WIDTH, shell)
        );

        // 2. Non-empty query + 0 rows + no diagnostic -> shell + EMPTY_HEIGHT (72px).
        core.query = "zzznomatch999".to_string();
        core.results.clear();
        core.search_diagnostic = None;
        assert_eq!(
            core.current_logical_size(),
            (
                PanelGeometry::DEFAULT_WIDTH,
                shell + PanelGeometry::EMPTY_HEIGHT
            )
        );

        // 3. Non-empty query + 0 rows + active diagnostic -> shell + DIAGNOSTIC_EMPTY_HEIGHT (76px).
        core.search_diagnostic = Some(SearchDiagnostic {
            kind: SearchDiagnosticKind::ScopeRestricted,
            title: "No files indexed in current scope".to_string(),
            detail: "Check indexed folder scope in Settings or run an index refresh.".to_string(),
            action_tab: Some("index".to_string()),
        });
        assert_eq!(
            core.current_logical_size(),
            (
                PanelGeometry::DEFAULT_WIDTH,
                shell + PanelGeometry::DIAGNOSTIC_EMPTY_HEIGHT
            )
        );

        // 4. Non-empty query + 1 result row (e.g. web fallback) + diagnostic -> normal row height.
        core.results.push(ResultRow {
            id: "web-fallback:google".to_string(),
            title: "Search Google for \"zzznomatch999\"".to_string(),
            subtitle: "https://www.google.com/search?q=zzznomatch999".to_string(),
            path: Some("https://www.google.com/search?q=zzznomatch999".to_string()),
            kind: ResultKind::WebQuicklink,
            availability: None,
            category_badge: Some("Web".to_string()),
            icon_data_uri: None,
            symbol: Some("globe".to_string()),
            snippet: None,
            pdf_page: None,
            has_preview: false,
            highlight_ranges: Vec::new(),
            mtime: None,
            size_bytes: None,
        });
        assert_eq!(
            core.current_logical_size(),
            (
                PanelGeometry::DEFAULT_WIDTH,
                shell + PanelGeometry::ROW_HEIGHT
            )
        );
    }

    #[test]
    fn host_core_handles_mira_discovery_provider_models_and_web_search_secrets() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::thread;

        let temp = create_smoke_temp_dir().unwrap();
        let db = temp.0.join("state-mira-models.sqlite");
        let engine = EngineHandle::open(&db).unwrap();
        let settings_path = temp.0.join("settings.json");
        let mut core = HostCore::new(
            engine,
            AppCatalog::default(),
            WinSettings {
                onboarding_completed: true,
                ..WinSettings::default()
            },
            settings_path.clone(),
            Box::new(SmokeMockDialog::default()),
            true,
            "en-US".to_string(),
        );

        // 1. Default snapshot has web_search disabled and zero leaked key.
        let initial_snap = core.settings_snapshot();
        assert!(!initial_snap.web_search_enabled);
        assert_eq!(initial_snap.web_search_provider, "");
        assert_eq!(initial_snap.web_search_base_url, "");
        assert!(!initial_snap.web_search_allow_fetch);
        assert!(!initial_snap.has_web_search_api_key);
        assert!(!core.resolved_web_search_config().enabled);

        // 2. Mock local Mira server serving `/.well-known/mira.json` and `/v1/models` (30 models).
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = thread::spawn(move || {
            for _ in 0..2 {
                let (mut sock, _) = listener.accept().unwrap();
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let body = if req.starts_with("GET /.well-known/mira.json ") {
                    serde_json::json!({
                        "service": "mira",
                        "version": "0.5.0",
                        "openai_base_url": format!("http://127.0.0.1:{port}/v1"),
                        "auth_required": false,
                        "capabilities": ["chat", "embeddings"],
                        "local_models": 20,
                        "cloud_providers": 10
                    })
                    .to_string()
                } else {
                    let data: Vec<_> = (1..=30)
                        .map(|i| serde_json::json!({ "id": format!("mira-model-{i:02}") }))
                        .collect();
                    serde_json::json!({ "data": data }).to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                sock.write_all(resp.as_bytes()).unwrap();
            }
        });

        let immediate = core.handle_ui_message(UiToHost::DiscoverMira {
            base_url: Some(format!("http://127.0.0.1:{port}")),
        });
        assert!(
            immediate.is_empty(),
            "DiscoverMira must run off the UI thread"
        );

        let mut mira_reply = None;
        for _ in 0..80 {
            let drained = core.handle_ui_message(UiToHost::PollAsyncResults);
            if !drained.is_empty() {
                mira_reply = Some(drained);
                break;
            }
            thread::sleep(Duration::from_millis(15));
        }
        let mira_effects = mira_reply.expect("background Mira discovery reply");
        assert!(matches!(
            mira_effects.as_slice(),
            [HostEffect::SendToSettings(HostToUi::MiraDiscoveryResult {
                ok: true,
                version: Some(v),
                openai_base_url: Some(url),
                auth_required: false,
                local_models: 20,
                cloud_providers: 10,
                error: None,
            })] if v == "0.5.0" && url == &format!("http://127.0.0.1:{port}/v1")
        ));

        // 3. Save Mira provider and fetch >20 models via FetchProviderModels off the UI thread.
        let _ = core.handle_ui_message(UiToHost::SaveAiProvider {
            id: Some("mira".to_string()),
            name: "Mira".to_string(),
            base_url: format!("http://127.0.0.1:{port}/v1"),
            model: "mira-model-01".to_string(),
            api_format: Some("openai_chat".to_string()),
            api_key: None,
            clear_api_key: false,
            set_active: true,
        });
        let immediate_models = core.handle_ui_message(UiToHost::FetchProviderModels {
            provider_id: "mira".to_string(),
        });
        assert!(
            immediate_models.is_empty(),
            "FetchProviderModels must run off the UI thread"
        );

        let mut models_reply = None;
        for _ in 0..80 {
            let drained = core.handle_ui_message(UiToHost::PollAsyncResults);
            if !drained.is_empty() {
                models_reply = Some(drained);
                break;
            }
            thread::sleep(Duration::from_millis(15));
        }
        let model_effects = models_reply.expect("background ProviderModelsResult reply");
        match model_effects.as_slice() {
            [
                HostEffect::SendToAgent(HostToUi::ProviderModelsResult {
                    provider_id,
                    models,
                    error: None,
                }),
            ] => {
                assert_eq!(provider_id, "mira");
                assert_eq!(models.len(), 30);
                assert_eq!(models[0], "mira-model-01");
                assert_eq!(models[29], "mira-model-30");
            }
            other => panic!("unexpected FetchProviderModels effects: {other:?}"),
        }
        srv.join().unwrap();

        // 4. Web Search config validates SearXNG endpoint & stores API key strictly in DPAPI SecretStore.
        let missing_searxng = core.handle_ui_message(UiToHost::SetWebSearchConfig {
            enabled: true,
            provider: "searxng".to_string(),
            base_url: String::new(),
            allow_fetch: true,
            api_key: None,
            clear_api_key: false,
        });
        assert!(
            missing_searxng.iter().any(|e| matches!(
                e,
                HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
            )),
            "SearXNG without base_url must fail validation"
        );
        assert!(!core.settings().web_search_enabled);

        let secret = "exa-live-secret-token-xyz-123";
        let _ = core.handle_ui_message(UiToHost::SetWebSearchConfig {
            enabled: true,
            provider: "exa".to_string(),
            base_url: String::new(),
            allow_fetch: true,
            api_key: Some(secret.to_string()),
            clear_api_key: false,
        });
        let snap = core.settings_snapshot();
        assert!(snap.web_search_enabled);
        assert_eq!(snap.web_search_provider, "exa");
        assert!(snap.web_search_allow_fetch);
        assert!(snap.has_web_search_api_key);
        let snap_json = serde_json::to_string(&snap).unwrap();
        assert!(!snap_json.contains(secret));
        let settings_disk = std::fs::read_to_string(&settings_path).unwrap();
        assert!(!settings_disk.contains(secret));
        let resolved = core.resolved_web_search_config();
        assert!(resolved.enabled);
        assert_eq!(resolved.provider, "exa");
        assert_eq!(resolved.api_key.as_deref(), Some(secret));
        assert!(resolved.allow_web_fetch);
    }

    #[test]
    fn host_core_persists_clipboard_feedback_toggles_and_skips_already_top_disk_rewrite() {
        let temp = create_smoke_temp_dir().unwrap();
        let db = temp.0.join("state-clip-feedback.sqlite");
        let engine = EngineHandle::open(&db).unwrap();
        let settings_path = temp.0.join("settings.json");
        let mut core = HostCore::new(
            engine,
            AppCatalog::default(),
            WinSettings {
                onboarding_completed: true,
                clipboard_enabled: true,
                ..WinSettings::default()
            },
            settings_path.clone(),
            Box::new(SmokeMockDialog::default()),
            true,
            "zh-CN".to_string(),
        );

        let initial_snap = core.settings_snapshot();
        assert!(!initial_snap.clipboard_feedback_sound);
        assert!(!initial_snap.clipboard_feedback_hud);

        let effects = core.handle_ui_message(UiToHost::SetClipboardFeedback {
            sound: false,
            hud: true,
        });
        assert!(effects.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                if !s.clipboard_feedback_sound && s.clipboard_feedback_hud
        )));
        let reloaded = WinSettings::load(&settings_path).unwrap();
        assert!(!reloaded.clipboard_feedback_sound);
        assert!(reloaded.clipboard_feedback_hud);

        // First system clipboard text capture records and flushes to disk.
        let first = core.record_system_clipboard_change_with_outcome(
            501,
            false,
            Some("dedup-me".to_string()),
            Some("Code".to_string()),
        );
        assert!(matches!(
            first,
            crate::clipboard::ClipboardRecordOutcome::Recorded(_)
        ));
        core.flush_clipboard_persistence().unwrap();
        let clip_path = core.clipboard.path().to_path_buf();
        assert!(clip_path.is_file());
        assert_eq!(core.clipboard.items.len(), 1);

        // Remove disk file temporarily to prove consecutive identical copy (AlreadyTop) skips disk rewrite.
        std::fs::remove_file(&clip_path).unwrap();
        let second = core.record_system_clipboard_change_with_outcome(
            502,
            false,
            Some("dedup-me".to_string()),
            Some("Code".to_string()),
        );
        assert!(matches!(
            second,
            crate::clipboard::ClipboardRecordOutcome::AlreadyTop(_)
        ));
        core.flush_clipboard_persistence().unwrap();
        assert_eq!(core.clipboard.items.len(), 1);
        assert!(
            !clip_path.exists(),
            "AlreadyTop copy must skip redundant clipboard-history.json disk rewrite"
        );
    }
}
