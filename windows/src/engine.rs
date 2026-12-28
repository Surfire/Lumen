//! In-process handle to `lumen`'s persistent `SearchSession` and background indexer.

use crate::protocol::{
    ContentCoverageView, ContentScopePreviewView, ExternalVolumeView, FileDiagnosisView,
    ImageCoverageView, IndexScopeView, IndexStatusView, NoiseSubfolderView, ScanProgressView,
    SemanticCoverageView,
};
use anyhow::Result;
use lumen::{
    DiagnoseReason, GemmaSearchSession, Hit, LocalHttpPolicy, LocalOpenAiConfig, LocalOpenAiWorker,
    Mode, ScanPhase, ScanProgressReporter, ScanStats, Scope, SearchSession, SemanticSearchSession,
    WatchStop,
};
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const GEMMA_IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const LOW_RAM_GEMMA_IDLE_TIMEOUT: Duration = Duration::from_secs(2 * 60);
const BATTERY_GEMMA_IDLE_TIMEOUT: Duration = Duration::from_secs(90);
const LOW_POWER_GEMMA_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

fn adaptive_gemma_idle_timeout_for(
    tier: lumen::MemoryTier,
    on_battery: bool,
    low_power: bool,
) -> Duration {
    if low_power {
        return LOW_POWER_GEMMA_IDLE_TIMEOUT;
    }
    if on_battery {
        return BATTERY_GEMMA_IDLE_TIMEOUT;
    }
    match tier {
        lumen::MemoryTier::Low => LOW_RAM_GEMMA_IDLE_TIMEOUT,
        lumen::MemoryTier::Balanced | lumen::MemoryTier::High => GEMMA_IDLE_TIMEOUT,
    }
}

fn adaptive_gemma_idle_timeout() -> Duration {
    adaptive_gemma_idle_timeout_for(
        lumen::memory_tier(),
        lumen::on_battery_power(),
        lumen::low_power_mode(),
    )
}

fn watch_content_drain_cooldown(on_battery: bool, low_power: bool) -> Duration {
    if low_power {
        Duration::from_secs(60)
    } else if on_battery {
        Duration::from_secs(30)
    } else {
        Duration::from_secs(10)
    }
}

fn background_status_refresh_interval(
    settings_visible: bool,
    on_battery: bool,
    low_power: bool,
) -> Option<Duration> {
    if settings_visible {
        Some(Duration::from_secs(2))
    } else if low_power {
        None
    } else if on_battery {
        Some(Duration::from_secs(45))
    } else {
        Some(Duration::from_secs(15))
    }
}

const SCAN_PROGRESS_NOTIFY_INTERVAL: Duration = Duration::from_millis(250);

/// Lifecycle notifications emitted by the background indexer / file watcher.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineEvent {
    Ready,
    Updated,
    ReindexFailed,
}

/// Runtime semantic embedding configuration mirrored from `WinSettings` into `EngineHandle`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EmbeddingRuntimeConfig {
    pub enabled: bool,
    pub backend: String,
    pub local_openai_url: String,
    pub local_openai_model: String,
    pub allow_lan_http: bool,
}

#[derive(Clone, Debug)]
struct EngineRuntimeState {
    indexing: bool,
    message: Option<String>,
    watch_started: bool,
    watcher_state: String,
    watcher_error: Option<String>,
    preserve_action_error: bool,
    scan_progress: Option<ScanProgressView>,
    content_running: bool,
    content_failed: u64,
    content_error: Option<String>,
    semantic_running: bool,
    semantic_error: Option<String>,
    image_running: bool,
}

impl Default for EngineRuntimeState {
    fn default() -> Self {
        Self {
            indexing: false,
            message: None,
            watch_started: false,
            watcher_state: "idle".to_string(),
            watcher_error: None,
            preserve_action_error: false,
            scan_progress: None,
            content_running: false,
            content_failed: 0,
            content_error: None,
            semantic_running: false,
            semantic_error: None,
            image_running: false,
        }
    }
}

/// RAII guard keeping built-in Gemma workers halted while managed model files are deleted.
pub struct GemmaUninstallGuard {
    stop_flag: Arc<AtomicBool>,
}

impl Drop for GemmaUninstallGuard {
    fn drop(&mut self) {
        self.stop_flag.store(false, Ordering::Release);
    }
}

#[derive(Default)]
struct WatchControl {
    stop: Option<Arc<WatchStop>>,
    thread: Option<JoinHandle<()>>,
    notifier: Option<Arc<dyn Fn(EngineEvent) + Send + Sync>>,
}

#[derive(Default)]
struct ContentDrainState {
    active: bool,
    pending: bool,
    immediate: bool,
    stop: Option<Arc<AtomicBool>>,
    heavy_stop: Option<Arc<AtomicBool>>,
    last_started: Option<Instant>,
    notifier: Option<Arc<dyn Fn(EngineEvent) + Send + Sync>>,
}

#[derive(Default)]
struct ContentDrainControl {
    state: Mutex<ContentDrainState>,
    condvar: Condvar,
    thread: Mutex<Option<JoinHandle<()>>>,
}

type CachedLocalOpenAiSession = (LocalOpenAiConfig, Arc<SemanticSearchSession>);

/// Persistent in-process search session handle backed by `lumen`.
#[derive(Clone)]
pub struct EngineHandle {
    db_path: PathBuf,
    session: Arc<Mutex<Option<SearchSession>>>,
    slow_session: Arc<Mutex<Option<SearchSession>>>,
    gemma_session: Arc<Mutex<Option<Arc<GemmaSearchSession>>>>,
    local_openai_session: Arc<Mutex<Option<CachedLocalOpenAiSession>>>,
    last_gemma_used: Arc<Mutex<Option<Instant>>>,
    gemma_reaper_running: Arc<AtomicBool>,
    gemma_reaper_signal: Arc<(Mutex<bool>, Condvar)>,
    gemma_stop_requested: Arc<AtomicBool>,
    gemma_index_lock: Arc<Mutex<()>>,
    state: Arc<Mutex<EngineRuntimeState>>,
    cached_status_view: Arc<Mutex<Option<IndexStatusView>>>,
    cached_scope_view: Arc<Mutex<Option<IndexScopeView>>>,
    settings_visible: Arc<AtomicBool>,
    last_status_refresh: Arc<Mutex<Option<Instant>>>,
    reindexing: Arc<AtomicBool>,
    file_indexing_enabled: Arc<AtomicBool>,
    indexing_paused: Arc<AtomicBool>,
    allow_heavy_on_battery: Arc<AtomicBool>,
    mft_enabled: Arc<AtomicBool>,
    volume_telemetry: Arc<Mutex<Vec<lumen::VolumeInitialScanTelemetry>>>,
    embedding_config: Arc<Mutex<EmbeddingRuntimeConfig>>,
    write_lock: Arc<Mutex<()>>,
    watch_ctrl_lock: Arc<Mutex<()>>,
    watch_control: Arc<Mutex<WatchControl>>,
    content_drain: Arc<ContentDrainControl>,
    #[cfg(test)]
    session_open_count: Arc<std::sync::atomic::AtomicUsize>,
    #[cfg(test)]
    drain_cooldown_override: Arc<Mutex<Option<Duration>>>,
    #[cfg(test)]
    low_power_override: Arc<Mutex<Option<bool>>>,
    #[cfg(test)]
    on_battery_override: Arc<Mutex<Option<bool>>>,
}

impl EngineHandle {
    pub fn open_default() -> Result<Self> {
        Self::open(&crate::paths::database_path())
    }

    /// Validates a loopback Local OpenAI endpoint and probes its embedding vector dimensions.
    pub fn test_local_openai_embedding(
        url: &str,
        model: &str,
    ) -> std::result::Result<usize, String> {
        test_local_openai_embedding(url, model)
    }

    /// Validates a local/LAN Local OpenAI endpoint under `policy` and probes its embedding vector dimensions.
    pub fn test_local_openai_embedding_with_policy(
        url: &str,
        model: &str,
        policy: LocalHttpPolicy,
    ) -> std::result::Result<usize, String> {
        test_local_openai_embedding_with_policy(url, model, policy)
    }

    pub fn open(db_path: &Path) -> Result<Self> {
        Self::open_with_indexing(db_path, true)
    }

    pub fn open_with_indexing(db_path: &Path, file_indexing_enabled: bool) -> Result<Self> {
        let session = if file_indexing_enabled && db_path.exists() {
            Some(SearchSession::open(db_path)?)
        } else {
            None
        };
        #[cfg(test)]
        let initial_opens = usize::from(session.is_some());
        let mut initial_rt = EngineRuntimeState::default();
        if !file_indexing_enabled {
            initial_rt.watcher_state = "disabled".to_string();
        }
        let initial_embed_cfg = EmbeddingRuntimeConfig::default();
        let initial_status = if file_indexing_enabled {
            Self::build_status_from_session(
                session.as_ref(),
                Some(db_path),
                &initial_rt,
                false,
                &initial_embed_cfg,
            )
        } else {
            Self::disabled_status_view()
        };
        let handle = Self {
            db_path: db_path.to_path_buf(),
            session: Arc::new(Mutex::new(session)),
            slow_session: Arc::new(Mutex::new(None)),
            gemma_session: Arc::new(Mutex::new(None)),
            local_openai_session: Arc::new(Mutex::new(None)),
            last_gemma_used: Arc::new(Mutex::new(None)),
            gemma_reaper_running: Arc::new(AtomicBool::new(false)),
            gemma_reaper_signal: Arc::new((Mutex::new(false), Condvar::new())),
            gemma_stop_requested: Arc::new(AtomicBool::new(!file_indexing_enabled)),
            gemma_index_lock: Arc::new(Mutex::new(())),
            state: Arc::new(Mutex::new(initial_rt)),
            cached_status_view: Arc::new(Mutex::new(Some(initial_status))),
            cached_scope_view: Arc::new(Mutex::new(None)),
            settings_visible: Arc::new(AtomicBool::new(false)),
            last_status_refresh: Arc::new(Mutex::new(None)),
            reindexing: Arc::new(AtomicBool::new(false)),
            file_indexing_enabled: Arc::new(AtomicBool::new(file_indexing_enabled)),
            indexing_paused: Arc::new(AtomicBool::new(false)),
            allow_heavy_on_battery: Arc::new(AtomicBool::new(false)),
            mft_enabled: Arc::new(AtomicBool::new(true)),
            volume_telemetry: Arc::new(Mutex::new(Vec::new())),
            embedding_config: Arc::new(Mutex::new(initial_embed_cfg)),
            write_lock: Arc::new(Mutex::new(())),
            watch_ctrl_lock: Arc::new(Mutex::new(())),
            watch_control: Arc::new(Mutex::new(WatchControl::default())),
            content_drain: Arc::new(ContentDrainControl::default()),
            #[cfg(test)]
            session_open_count: Arc::new(std::sync::atomic::AtomicUsize::new(initial_opens)),
            #[cfg(test)]
            drain_cooldown_override: Arc::new(Mutex::new(None)),
            #[cfg(test)]
            low_power_override: Arc::new(Mutex::new(None)),
            #[cfg(test)]
            on_battery_override: Arc::new(Mutex::new(None)),
        };
        handle.sync_runtime_to_cached_status();
        Ok(handle)
    }

    /// Updates whether NTFS MFT acceleration is requested for future initial builds / reindexes.
    /// Intentionally does NOT trigger an immediate rescan.
    pub fn set_mft_enabled(&self, enabled: bool) {
        self.mft_enabled.store(enabled, Ordering::Release);
    }

    /// Returns whether NTFS MFT acceleration is currently enabled in runtime policy.
    pub fn mft_enabled(&self) -> bool {
        self.mft_enabled.load(Ordering::Acquire)
    }

    /// Returns the latest locally aggregated per-volume initial-build / recovery telemetry.
    pub fn volume_telemetry(&self) -> Vec<lumen::VolumeInitialScanTelemetry> {
        self.volume_telemetry
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    /// Builds a fresh `WindowsInitialIndexPolicy` backed by the runtime `mft_enabled` toggle,
    /// `WindowsMftProvider`, and local telemetry sink.
    pub fn build_initial_index_policy(&self) -> lumen::WindowsInitialIndexPolicy {
        let telemetry_slot = Arc::clone(&self.volume_telemetry);
        lumen::WindowsInitialIndexPolicy {
            mft_enabled: self.mft_enabled(),
            provider: Some(Arc::new(crate::mft::WindowsMftProvider::default())),
            on_telemetry: Some(Arc::new(move |items| {
                if let Ok(mut guard) = telemetry_slot.lock() {
                    *guard = items;
                }
            })),
        }
    }

    /// Updates the runtime semantic embedding configuration and triggers background indexing if enabled.
    pub fn set_embedding_config(&self, cfg: EmbeddingRuntimeConfig) {
        let normalized = EmbeddingRuntimeConfig {
            enabled: cfg.enabled,
            backend: crate::settings::normalize_embedding_backend(&cfg.backend).to_string(),
            local_openai_url: cfg
                .local_openai_url
                .trim()
                .trim_end_matches('/')
                .to_string(),
            local_openai_model: cfg.local_openai_model.trim().to_string(),
            allow_lan_http: cfg.allow_lan_http,
        };
        if let Ok(mut guard) = self.embedding_config.lock() {
            *guard = normalized.clone();
        }
        if let Ok(mut session_guard) = self.local_openai_session.lock()
            && let Some((cached_cfg, _)) = session_guard.as_ref()
            && (cached_cfg.allow_lan_http != normalized.allow_lan_http
                || cached_cfg.url != normalized.local_openai_url
                || cached_cfg.model != normalized.local_openai_model)
        {
            *session_guard = None;
        }
        if let Ok(mut st) = self.state.lock() {
            st.semantic_error = None;
        }
        let _ = self.refresh_cached_status();
        if normalized.enabled {
            self.maybe_start_background_index_pipeline(self.current_notifier(), false);
        }
    }

    fn current_embedding_config(&self) -> EmbeddingRuntimeConfig {
        self.embedding_config
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    fn current_notifier(&self) -> Option<Arc<dyn Fn(EngineEvent) + Send + Sync>> {
        self.watch_control
            .lock()
            .ok()
            .and_then(|wc| wc.notifier.clone())
    }

    fn record_notifier(&self, notifier: &Arc<dyn Fn(EngineEvent) + Send + Sync>) {
        if let Ok(mut wc) = self.watch_control.lock()
            && wc.notifier.is_none()
        {
            wc.notifier = Some(Arc::clone(notifier));
        }
    }

    fn has_active_watch_or_drain(&self) -> bool {
        let watch_active = self
            .watch_control
            .lock()
            .ok()
            .is_some_and(|wc| wc.thread.is_some());
        let drain_active = self
            .content_drain
            .state
            .lock()
            .ok()
            .is_some_and(|st| st.active);
        let watch_started = self.state.lock().is_ok_and(|st| st.watch_started);
        watch_active || drain_active || watch_started
    }

    fn spawn_watch_state_sync(&self, paused: bool) {
        let handle = self.clone();
        let _ = std::thread::Builder::new()
            .name("lumen-win-watch-ctrl".to_string())
            .spawn(move || {
                let _guard = handle
                    .watch_ctrl_lock
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let currently_paused = handle.indexing_paused.load(Ordering::Acquire);
                if paused || currently_paused {
                    handle.pause_watcher();
                } else {
                    handle.resume_watcher();
                }
                let _ = handle.refresh_cached_status();
                if let Some(notifier) = handle.current_notifier() {
                    notifier(EngineEvent::Updated);
                }
                if !handle.indexing_paused.load(Ordering::Acquire) {
                    handle.maybe_start_background_index_pipeline(handle.current_notifier(), false);
                }
            });
    }

    /// Pauses or resumes background watching and content/semantic/image indexing pipelines
    /// without blocking the Win32 UI thread.
    pub fn set_settings_visible(&self, visible: bool) {
        self.settings_visible.store(visible, Ordering::Release);
    }

    fn is_low_power_mode(&self) -> bool {
        #[cfg(test)]
        {
            if let Some(custom) = self.low_power_override.lock().ok().and_then(|g| *g) {
                return custom;
            }
        }
        lumen::low_power_mode()
    }

    fn is_on_battery_power(&self) -> bool {
        #[cfg(test)]
        {
            if let Some(custom) = self.on_battery_override.lock().ok().and_then(|g| *g) {
                return custom;
            }
        }
        lumen::on_battery_power()
    }

    fn should_defer_heavy_work(&self) -> bool {
        self.is_low_power_mode()
            || (self.is_on_battery_power() && !self.allow_heavy_on_battery.load(Ordering::Acquire))
    }

    /// Single-session user override permitting heavy semantic/image indexing while on battery.
    /// Automatically resets to `false` when AC power returns; OS Low Power Mode still preempts.
    pub fn set_allow_heavy_on_battery(&self, allow: bool) {
        self.allow_heavy_on_battery.store(allow, Ordering::Release);
        if !allow
            && self.should_defer_heavy_work()
            && let Ok(st) = self.content_drain.state.lock()
            && let Some(heavy_stop) = st.heavy_stop.as_ref()
        {
            heavy_stop.store(true, Ordering::Release);
        }
        self.sync_runtime_to_cached_status();
        let notifier = self.current_notifier();
        if let Some(ref notify) = notifier {
            notify(EngineEvent::Updated);
        }
        if allow && !self.is_low_power_mode() {
            self.maybe_start_background_index_pipeline(notifier, false);
        }
    }

    /// Responds to OS power/Battery Saver transitions (`WM_POWERBROADCAST`).
    pub fn handle_power_status_changed(&self) {
        let on_battery = self.is_on_battery_power();
        if !on_battery {
            self.allow_heavy_on_battery.store(false, Ordering::Release);
        }
        let low_power = self.is_low_power_mode();
        let _ = self.evict_idle_gemma_session_after(adaptive_gemma_idle_timeout_for(
            lumen::memory_tier(),
            on_battery,
            low_power,
        ));
        self.sync_runtime_to_cached_status();
        let notifier = self.current_notifier();
        if self.should_defer_heavy_work() {
            // Preempt only heavy semantic/image stages without clearing `st.pending`
            // or blocking the caller thread, so any trailing `content_job` save stays
            // queued and converges into FTS in content-only mode.
            if let Ok(st) = self.content_drain.state.lock()
                && let Some(heavy_stop) = st.heavy_stop.as_ref()
            {
                heavy_stop.store(true, Ordering::Release);
            }
            if let Some(ref notify) = notifier {
                notify(EngineEvent::Updated);
            }
            return;
        }
        if let Some(ref notify) = notifier {
            notify(EngineEvent::Updated);
        }
        self.maybe_start_background_index_pipeline(notifier, false);
    }

    /// Returns whether file indexing is currently enabled in runtime policy.
    pub fn file_indexing_enabled(&self) -> bool {
        self.file_indexing_enabled.load(Ordering::Acquire)
    }

    fn disabled_status_view() -> IndexStatusView {
        IndexStatusView {
            file_indexing_enabled: false,
            ready: false,
            indexing: false,
            total_items: 0,
            message: None,
            watcher_state: "disabled".to_string(),
            watcher_error: None,
            indexing_paused: false,
            battery_paused: false,
            allow_heavy_on_battery: false,
            scan_progress: None,
            ..IndexStatusView::default()
        }
    }

    /// Enables or disables local file indexing at runtime.
    ///
    /// When disabled (`false`), stops active background work and watcher, drops all in-memory
    /// search/SQLite/semantic sessions (`session`, `slow_session`, `gemma_session`,
    /// `local_openai_session`) to genuinely release RAM while keeping the on-disk `.sqlite`
    /// database intact, trims the process working set on Windows, and notifies listeners.
    /// When re-enabled (`true`), reopens `SearchSession` if the DB exists, restarts the watcher
    /// and background index pipeline, refreshes status, and notifies listeners.
    pub fn set_file_indexing_enabled(&self, enabled: bool) {
        self.file_indexing_enabled.store(enabled, Ordering::Release);
        if !enabled {
            self.gemma_stop_requested.store(true, Ordering::Release);
            self.pause_watcher();
            if let Ok(mut st) = self.state.lock() {
                st.indexing = false;
                st.message = None;
                st.watcher_state = "disabled".to_string();
                st.watcher_error = None;
                st.scan_progress = None;
                st.content_running = false;
                st.semantic_running = false;
                st.image_running = false;
            }
            if let Ok(mut guard) = self.session.lock() {
                *guard = None;
            }
            self.invalidate_slow_session();
            self.reset_gemma_session();
            if let Ok(mut cached) = self.cached_status_view.lock() {
                *cached = Some(Self::disabled_status_view());
            }
            trim_current_process_working_set();
            if let Some(notifier) = self.current_notifier() {
                notifier(EngineEvent::Updated);
            }
            return;
        }

        self.gemma_stop_requested.store(false, Ordering::Release);
        let paused = self.indexing_paused.load(Ordering::Acquire);
        if let Ok(mut st) = self.state.lock()
            && st.watcher_state == "disabled"
        {
            st.watcher_state = if paused {
                "paused".to_string()
            } else if st.watch_started {
                "watching".to_string()
            } else {
                "idle".to_string()
            };
        }
        if self.db_path.exists()
            && let Ok(mut guard) = self.session.lock()
            && guard.is_none()
            && let Ok(fresh) = SearchSession::open(&self.db_path)
        {
            #[cfg(test)]
            self.session_open_count.fetch_add(1, Ordering::AcqRel);
            *guard = Some(fresh);
        }
        let _ = self.refresh_cached_status();
        if !paused {
            self.resume_watcher();
            self.maybe_start_background_index_pipeline(self.current_notifier(), false);
        }
        if let Some(notifier) = self.current_notifier() {
            notifier(EngineEvent::Updated);
        }
    }

    pub fn set_indexing_paused(&self, paused: bool) {
        if !self.file_indexing_enabled() {
            return;
        }
        let prev = self.indexing_paused.swap(paused, Ordering::AcqRel);
        if paused {
            if let Ok(mut st) = self.state.lock() {
                st.watcher_state = "paused".to_string();
                st.content_running = false;
                st.semantic_running = false;
                st.image_running = false;
            }
            self.sync_runtime_to_cached_status();
            if self.has_active_watch_or_drain() {
                self.spawn_watch_state_sync(true);
            }
            if !prev && let Some(notifier) = self.current_notifier() {
                notifier(EngineEvent::Updated);
            }
        } else {
            if let Ok(mut st) = self.state.lock() {
                st.watcher_state = if st.watch_started {
                    "watching".to_string()
                } else {
                    "idle".to_string()
                };
                if st.watcher_error.as_deref() == Some("Paused") {
                    st.watcher_error = None;
                }
            }
            self.sync_runtime_to_cached_status();
            if self.has_active_watch_or_drain() {
                self.spawn_watch_state_sync(false);
            } else {
                self.maybe_start_background_index_pipeline(self.current_notifier(), false);
            }
            if let Some(notifier) = self.current_notifier() {
                notifier(EngineEvent::Updated);
            }
        }
    }

    /// Clears watcher errors, unpauses indexing, and restarts the background file watcher
    /// without blocking the Win32 UI thread.
    pub fn restart_watcher(&self) {
        if !self.file_indexing_enabled() {
            return;
        }
        self.indexing_paused.store(false, Ordering::Release);
        if let Ok(mut st) = self.state.lock() {
            st.watcher_error = None;
            st.preserve_action_error = false;
            st.watcher_state = if st.watch_started {
                "watching".to_string()
            } else {
                "idle".to_string()
            };
        }
        self.sync_runtime_to_cached_status();
        if self.has_active_watch_or_drain() {
            let handle = self.clone();
            let _ = std::thread::Builder::new()
                .name("lumen-win-watch-ctrl".to_string())
                .spawn(move || {
                    let _guard = handle
                        .watch_ctrl_lock
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    handle.pause_watcher();
                    if !handle.indexing_paused.load(Ordering::Acquire) {
                        handle.resume_watcher();
                    }
                    let _ = handle.refresh_cached_status();
                    if let Some(notifier) = handle.current_notifier() {
                        notifier(EngineEvent::Updated);
                    }
                    if !handle.indexing_paused.load(Ordering::Acquire) {
                        handle.maybe_start_background_index_pipeline(
                            handle.current_notifier(),
                            false,
                        );
                    }
                });
        } else {
            self.maybe_start_background_index_pipeline(self.current_notifier(), false);
        }
        if let Some(notifier) = self.current_notifier() {
            notifier(EngineEvent::Updated);
        }
    }

    /// Computes a read-only preview of what a proposed content scope would index.
    pub fn preview_content_scope(&self, scope: &IndexScopeView) -> Result<ContentScopePreviewView> {
        if !self.db_path.exists() {
            return Ok(ContentScopePreviewView::default());
        }
        let roots = parse_scope_paths(&scope.content_roots);
        if roots.is_empty() {
            return Ok(ContentScopePreviewView::default());
        }
        let filter = content_filter_from_view(scope);
        let preview = lumen::preview_content_scope(&self.db_path, roots, Some(filter))?;
        Ok(ContentScopePreviewView {
            total_files: preview.total_files,
            pdf: preview.by_category.pdf,
            docx: preview.by_category.docx,
            text: preview.by_category.text,
            images: preview.by_category.images,
            code: preview.by_category.code,
            top_subfolders: preview
                .top_subfolders
                .into_iter()
                .map(|sub| NoiseSubfolderView {
                    name: sub.name,
                    path: sub.path,
                    count: sub.count,
                    suggested_noise: sub.suggested_noise,
                    noise_reason: sub.noise_reason,
                })
                .collect(),
        })
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    /// Opens the read-only `SearchSession` against `db_path` only when no live session exists.
    /// Preserves any existing `NameFast` SoA index and cached `GemmaSearchSession`.
    pub fn reload(&self) -> Result<bool> {
        if !self.db_path.exists() {
            return Ok(false);
        }
        let mut guard = self
            .session
            .lock()
            .map_err(|_| anyhow::anyhow!("search session lock poisoned"))?;
        if guard.is_some() {
            return Ok(true);
        }
        *guard = Some(SearchSession::open(&self.db_path)?);
        self.invalidate_slow_session();
        #[cfg(test)]
        self.session_open_count.fetch_add(1, Ordering::Relaxed);
        Ok(true)
    }

    /// Unconditionally reopens the read-only `SearchSession` (e.g. after a full scope rewrite).
    pub fn force_reload_session(&self) -> Result<bool> {
        if !self.db_path.exists() {
            return Ok(false);
        }
        let fresh = SearchSession::open(&self.db_path)?;
        let mut guard = self
            .session
            .lock()
            .map_err(|_| anyhow::anyhow!("search session lock poisoned"))?;
        *guard = Some(fresh);
        self.invalidate_slow_session();
        #[cfg(test)]
        self.session_open_count.fetch_add(1, Ordering::Relaxed);
        Ok(true)
    }

    fn invalidate_slow_session(&self) {
        if let Ok(mut slow) = self.slow_session.lock() {
            *slow = None;
        }
    }

    /// Clears any cached `GemmaSearchSession` and Local OpenAI semantic session.
    pub fn reset_gemma_session(&self) {
        if let Ok(mut guard) = self.gemma_session.lock() {
            *guard = None;
        }
        if let Ok(mut guard) = self.local_openai_session.lock() {
            *guard = None;
        }
        if let Ok(mut used) = self.last_gemma_used.lock() {
            *used = None;
        }
        let (lock, cvar) = &*self.gemma_reaper_signal;
        if let Ok(mut stop) = lock.lock() {
            *stop = true;
            cvar.notify_all();
        }
    }

    /// Halts all active background and on-demand Gemma indexing/search sessions and blocks new
    /// ones from starting until the returned [`GemmaUninstallGuard`] is dropped.
    pub fn begin_gemma_uninstall(&self) -> GemmaUninstallGuard {
        self.gemma_stop_requested.store(true, Ordering::Release);
        self.stop_content_drain();
        self.reset_gemma_session();
        // Wait for any in-flight manual `run_gemma_index_now()` to finish aborting and drop its
        // `GemmaWorker` (which kills and waits `llama-server.exe` + JobHandle).
        let _idx = self
            .gemma_index_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        GemmaUninstallGuard {
            stop_flag: Arc::clone(&self.gemma_stop_requested),
        }
    }

    /// Drops `gemma_session` if it has been inactive past the hardware-adaptive idle timeout.
    pub fn evict_idle_gemma_session(&self) -> bool {
        self.evict_idle_gemma_session_after(adaptive_gemma_idle_timeout())
    }

    fn evict_idle_gemma_session_after(&self, max_idle: Duration) -> bool {
        let is_idle = self
            .last_gemma_used
            .lock()
            .ok()
            .and_then(|ts| *ts)
            .is_some_and(|last| last.elapsed() >= max_idle);
        if !is_idle {
            return false;
        }
        let Ok(mut guard) = self.gemma_session.try_lock() else {
            return false;
        };
        if guard.as_ref().is_some_and(|s| Arc::strong_count(s) > 1) {
            return false;
        }
        let mut used = match self.last_gemma_used.lock() {
            Ok(used) => used,
            Err(_) => return false,
        };
        if used.is_some_and(|last| last.elapsed() >= max_idle) {
            *guard = None;
            *used = None;
            true
        } else {
            false
        }
    }

    fn mark_gemma_used(&self) {
        if let Ok(mut used) = self.last_gemma_used.lock() {
            *used = Some(Instant::now());
        }
        self.ensure_gemma_idle_reaper();
    }

    fn clear_gemma_used(&self) {
        if let Ok(mut used) = self.last_gemma_used.lock() {
            *used = None;
        }
    }

    fn ensure_gemma_idle_reaper(&self) {
        if self
            .gemma_reaper_running
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let (lock, _) = &*self.gemma_reaper_signal;
        if let Ok(mut stop) = lock.lock() {
            *stop = false;
        }
        let handle = self.clone();
        if std::thread::Builder::new()
            .name("lumen-win-gemma-idle".to_string())
            .spawn(move || {
                lumen::set_background_thread_priority();
                loop {
                    let (lock, cvar) = &*handle.gemma_reaper_signal;
                    let stop_now = {
                        let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                        if *guard {
                            true
                        } else {
                            let (guard, _) = cvar
                                .wait_timeout(guard, Duration::from_secs(30))
                                .unwrap_or_else(|e| e.into_inner());
                            *guard
                        }
                    };
                    if stop_now {
                        break;
                    }
                    let _ = handle.evict_idle_gemma_session_after(adaptive_gemma_idle_timeout());
                    let still_warm = handle
                        .gemma_session
                        .lock()
                        .map(|g| g.is_some())
                        .unwrap_or(false);
                    if !still_warm {
                        break;
                    }
                }
                handle.gemma_reaper_running.store(false, Ordering::Release);
            })
            .is_err()
        {
            self.gemma_reaper_running.store(false, Ordering::Release);
        }
    }

    /// Synchronously scans `root` into this handle's database and reloads the session.
    pub fn index_directory(&self, root: &Path, documents: bool) -> Result<ScanStats> {
        let _write_guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.pause_watcher();
        if let Some(parent) = self.db_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let scope = Scope {
            roots: vec![root.to_path_buf()],
            documents,
            ..Scope::default()
        };
        let stats_res = lumen::scan(&self.db_path, &scope);
        if stats_res.is_ok() {
            let _ = self.reload()?;
            self.invalidate_slow_session();
            self.set_runtime_state(false, None);
            let _ = self.refresh_cached_status();
        }
        self.resume_watcher();
        stats_res
    }

    /// Returns the default Windows user scope (`%USERPROFILE%` + Start Menu roots,
    /// fast name-only cold start).
    pub fn default_scope() -> Scope {
        #[cfg(windows)]
        {
            let mut roots: Vec<PathBuf> = Vec::new();
            let push_unique = |roots: &mut Vec<PathBuf>, candidate: PathBuf| {
                if candidate.is_dir()
                    && !roots.iter().any(|existing| {
                        existing
                            .to_string_lossy()
                            .eq_ignore_ascii_case(&candidate.to_string_lossy())
                    })
                {
                    roots.push(candidate);
                }
            };

            if let Some(profile) = std::env::var_os("USERPROFILE")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
            {
                push_unique(&mut roots, profile);
            }
            if let Some(appdata) = std::env::var_os("APPDATA")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
            {
                push_unique(
                    &mut roots,
                    appdata
                        .join("Microsoft")
                        .join("Windows")
                        .join("Start Menu")
                        .join("Programs"),
                );
            }
            if let Some(program_data) = std::env::var_os("ProgramData")
                .or_else(|| std::env::var_os("PROGRAMDATA"))
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
            {
                push_unique(
                    &mut roots,
                    program_data
                        .join("Microsoft")
                        .join("Windows")
                        .join("Start Menu")
                        .join("Programs"),
                );
            }
            if roots.is_empty() {
                roots.push(std::env::temp_dir());
            }
            Scope {
                roots,
                documents: false,
                ..Scope::default()
            }
        }
        #[cfg(not(windows))]
        {
            let root = std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir);
            Scope {
                roots: vec![root],
                documents: false,
                ..Scope::default()
            }
        }
    }

    /// Starts the persistent background scan + watch thread once on Windows.
    pub fn ensure_background_watch<F>(&self, on_event: F)
    where
        F: Fn(EngineEvent) + Send + Sync + 'static,
    {
        let should_start = match self.state.lock() {
            Ok(mut st) => {
                if st.watch_started {
                    false
                } else {
                    st.watch_started = true;
                    true
                }
            }
            Err(_) => false,
        };
        if !should_start {
            return;
        }

        let notifier: Arc<dyn Fn(EngineEvent) + Send + Sync> = Arc::new(on_event);
        if let Ok(mut wc) = self.watch_control.lock() {
            wc.notifier = Some(Arc::clone(&notifier));
        }

        #[cfg(windows)]
        if self.file_indexing_enabled() {
            self.spawn_watcher_thread(notifier);
        }
    }

    /// Signals the background watcher and any active content-drain thread to stop and joins them
    /// so exclusive `<db>-watch-lock` writers (like reindex/scope update) never fail with `WouldBlock`.
    fn pause_watcher(&self) {
        self.stop_content_drain();
        let handle = {
            let mut wc = self.watch_control.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(stop) = wc.stop.take() {
                stop.stop();
            }
            wc.thread.take()
        };
        if let Some(join) = handle {
            let _ = join.join();
        }
    }

    /// Respawns the background watcher thread if `ensure_background_watch` was previously active
    /// and background indexing is not currently paused.
    fn resume_watcher(&self) {
        if !self.file_indexing_enabled() || self.indexing_paused.load(Ordering::Acquire) {
            return;
        }
        let watch_started = self
            .state
            .lock()
            .map(|st| st.watch_started)
            .unwrap_or(false);
        if !watch_started {
            return;
        }
        let notifier = {
            let wc = self.watch_control.lock().unwrap_or_else(|e| e.into_inner());
            if wc.thread.is_some() {
                return;
            }
            wc.notifier.clone()
        };
        #[cfg(windows)]
        if let Some(notifier) = notifier {
            self.spawn_watcher_thread(notifier);
        }
        #[cfg(not(windows))]
        let _ = notifier;
    }

    #[cfg(windows)]
    fn spawn_watcher_thread(&self, notifier: Arc<dyn Fn(EngineEvent) + Send + Sync>) {
        let mut wc = self.watch_control.lock().unwrap_or_else(|e| e.into_inner());
        if wc.thread.is_some() {
            return;
        }
        let stop = Arc::new(WatchStop::new());
        let stop_bg = Arc::clone(&stop);
        let handle = self.clone();
        if let Ok(join) = std::thread::Builder::new()
            .name("lumen-win-engine-watch".to_string())
            .spawn(move || {
                lumen::set_background_thread_priority();
                handle.run_windows_watch_loop(stop_bg, notifier);
            })
        {
            wc.stop = Some(stop);
            wc.thread = Some(join);
        }
    }

    fn stop_content_drain(&self) {
        let handle = {
            let mut thread_guard = self
                .content_drain
                .thread
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            {
                let mut st = self
                    .content_drain
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                st.pending = false;
                st.immediate = false;
                if let Some(stop) = st.stop.as_ref() {
                    stop.store(true, Ordering::Release);
                }
                if let Some(heavy_stop) = st.heavy_stop.as_ref() {
                    heavy_stop.store(true, Ordering::Release);
                }
                self.content_drain.condvar.notify_all();
            }
            thread_guard.take()
        };
        if let Some(join) = handle {
            let _ = join.join();
        }
    }

    fn start_scan_progress_reporter(
        &self,
        notifier: Option<Arc<dyn Fn(EngineEvent) + Send + Sync>>,
    ) -> Option<ScanProgressReporter> {
        let handle = self.clone();
        let last_notify = Mutex::new(Instant::now() - SCAN_PROGRESS_NOTIFY_INTERVAL);
        let last_phase = Mutex::new(String::new());
        ScanProgressReporter::start(move |progress| {
            let phase_str = match progress.phase {
                ScanPhase::Preparing => "preparing",
                ScanPhase::Scanning => "scanning",
                ScanPhase::Finalizing => "finalizing",
                ScanPhase::Done => "done",
            }
            .to_string();
            let view = ScanProgressView {
                phase: phase_str.clone(),
                processed: progress.entries,
                total: progress.estimated_total,
                elapsed_ms: u64::try_from(progress.elapsed_ms).unwrap_or(u64::MAX),
                eta_ms: progress.eta_seconds.map(|s| s.saturating_mul(1000)),
            };
            if let Ok(mut st) = handle.state.lock() {
                st.scan_progress = Some(view.clone());
            }
            if let Ok(mut cached) = handle.cached_status_view.lock()
                && let Some(ref mut cached_view) = *cached
            {
                cached_view.scan_progress = Some(view);
            }
            let phase_changed = last_phase
                .lock()
                .map(|mut prev| {
                    let changed = *prev != phase_str;
                    if changed {
                        *prev = phase_str;
                    }
                    changed
                })
                .unwrap_or(false);
            let should_emit = phase_changed
                || last_notify
                    .lock()
                    .map(|mut last| {
                        if last.elapsed() >= SCAN_PROGRESS_NOTIFY_INTERVAL {
                            *last = Instant::now();
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
            if should_emit && let Some(ref notify) = notifier {
                notify(EngineEvent::Updated);
            }
            Ok(())
        })
        .ok()
    }

    fn maybe_refresh_cached_status(&self, force: bool) -> bool {
        if !force {
            let visible = self.settings_visible.load(Ordering::Acquire);
            let Some(min_gap) = background_status_refresh_interval(
                visible,
                self.is_on_battery_power(),
                self.is_low_power_mode(),
            ) else {
                return false;
            };
            if let Ok(last) = self.last_status_refresh.lock()
                && last.is_some_and(|ts| ts.elapsed() < min_gap)
            {
                return false;
            }
        }
        let _ = self.refresh_cached_status();
        true
    }

    fn emit_pipeline_update(
        &self,
        notifier: Option<&Arc<dyn Fn(EngineEvent) + Send + Sync>>,
        force_status: bool,
    ) {
        let _ = self.maybe_refresh_cached_status(force_status);
        if let Some(notify) = notifier {
            notify(EngineEvent::Updated);
        }
    }

    fn run_content_stage(
        &self,
        stop: &AtomicBool,
        notifier: Option<&Arc<dyn Fn(EngineEvent) + Send + Sync>>,
    ) -> Result<()> {
        if let Ok(mut st) = self.state.lock() {
            st.content_running = true;
            st.content_failed = 0;
            st.content_error = None;
        }
        self.emit_pipeline_update(notifier, false);

        let res = lumen::ContentBatch::stream(&self.db_path, 64, stop, |batch| {
            if batch.skipped > 0
                && let Ok(mut st) = self.state.lock()
            {
                st.content_failed = st.content_failed.saturating_add(batch.skipped as u64);
            }
            if batch.processed > 0 || batch.skipped > 0 {
                self.emit_pipeline_update(notifier, false);
            }
            if self.reindexing.load(Ordering::Acquire)
                || self.indexing_paused.load(Ordering::Acquire)
            {
                stop.store(true, Ordering::Release);
            }
            Ok(())
        });

        if let Ok(mut st) = self.state.lock() {
            st.content_running = false;
            if let Err(ref err) = res {
                st.content_error = Some(err.to_string());
            }
        }
        self.emit_pipeline_update(notifier, true);
        res
    }

    fn run_local_openai_embed_stage(
        &self,
        cfg: &LocalOpenAiConfig,
        stop: &AtomicBool,
        notifier: Option<&Arc<dyn Fn(EngineEvent) + Send + Sync>>,
    ) -> Result<usize> {
        if let Ok(mut st) = self.state.lock() {
            st.semantic_running = true;
            st.semantic_error = None;
        }
        self.emit_pipeline_update(notifier, false);

        let mut semantic_indexed = 0usize;
        let res = lumen::EmbedBatch::stream(
            &self.db_path,
            lumen::ModelBackend::LocalOpenAi(cfg),
            64,
            stop,
            |batch| {
                semantic_indexed = semantic_indexed.saturating_add(batch.new_embeddings);
                if batch.new_embeddings > 0 || batch.skipped_chunks > 0 {
                    self.emit_pipeline_update(notifier, false);
                }
                if self.reindexing.load(Ordering::Acquire)
                    || self.indexing_paused.load(Ordering::Acquire)
                    || self.should_defer_heavy_work()
                {
                    stop.store(true, Ordering::Release);
                }
                Ok(())
            },
        );

        if semantic_indexed > 0
            && let Ok(mut guard) = self.local_openai_session.lock()
        {
            *guard = None;
        }
        if let Ok(mut st) = self.state.lock() {
            st.semantic_running = false;
            if let Err(ref err) = res {
                st.semantic_error = Some(err.to_string());
            }
        }
        self.emit_pipeline_update(notifier, true);
        res.map(|()| semantic_indexed)
    }

    fn run_gemma_embed_stage(
        &self,
        model: &lumen::GemmaModel,
        stop: &AtomicBool,
        notifier: Option<&Arc<dyn Fn(EngineEvent) + Send + Sync>>,
    ) -> Result<usize> {
        if self.gemma_stop_requested.load(Ordering::Acquire) || stop.load(Ordering::Acquire) {
            return Ok(0);
        }
        if let Ok(mut st) = self.state.lock() {
            st.semantic_running = true;
            st.semantic_error = None;
        }
        self.emit_pipeline_update(notifier, false);

        let mut semantic_indexed = 0usize;
        let res = lumen::EmbedBatch::stream(
            &self.db_path,
            lumen::ModelBackend::Gemma(model),
            64,
            stop,
            |batch| {
                semantic_indexed = semantic_indexed.saturating_add(batch.new_embeddings);
                if batch.new_embeddings > 0 || batch.skipped_chunks > 0 {
                    self.emit_pipeline_update(notifier, false);
                }
                if self.reindexing.load(Ordering::Acquire)
                    || self.indexing_paused.load(Ordering::Acquire)
                    || self.gemma_stop_requested.load(Ordering::Acquire)
                    || self.should_defer_heavy_work()
                {
                    stop.store(true, Ordering::Release);
                }
                Ok(())
            },
        );

        if let Ok(mut st) = self.state.lock() {
            st.semantic_running = false;
            if let Err(ref err) = res {
                st.semantic_error = Some(err.to_string());
            }
        }
        self.emit_pipeline_update(notifier, true);
        res.map(|()| semantic_indexed)
    }

    fn run_image_embed_stage(
        &self,
        model: &lumen::GemmaModel,
        projector: &Path,
        stop: &AtomicBool,
        notifier: Option<&Arc<dyn Fn(EngineEvent) + Send + Sync>>,
    ) -> Result<usize> {
        if self.gemma_stop_requested.load(Ordering::Acquire) || stop.load(Ordering::Acquire) {
            return Ok(0);
        }
        if let Ok(mut st) = self.state.lock() {
            st.image_running = true;
        }
        self.emit_pipeline_update(notifier, false);

        let mut images_indexed = 0usize;
        let res = lumen::ImageSearchSession::index_stream(
            &self.db_path,
            model,
            projector,
            None,
            16,
            stop,
            |batch| {
                images_indexed = images_indexed.saturating_add(batch.indexed);
                if batch.indexed > 0 || batch.skipped > 0 {
                    self.emit_pipeline_update(notifier, false);
                }
                if self.reindexing.load(Ordering::Acquire)
                    || self.indexing_paused.load(Ordering::Acquire)
                    || self.gemma_stop_requested.load(Ordering::Acquire)
                    || self.should_defer_heavy_work()
                {
                    stop.store(true, Ordering::Release);
                }
                Ok(())
            },
        );

        if let Ok(mut st) = self.state.lock() {
            st.image_running = false;
        }
        self.emit_pipeline_update(notifier, true);
        res.map(|()| images_indexed)
    }

    fn content_drain_cooldown(&self) -> Duration {
        let low_power = self.is_low_power_mode();
        let on_battery = self.is_on_battery_power();
        #[cfg(test)]
        {
            if let Some(custom) = self.drain_cooldown_override.lock().ok().and_then(|g| *g) {
                return custom;
            }
        }
        watch_content_drain_cooldown(on_battery, low_power)
    }

    fn has_pending_pipeline_work(
        &self,
        has_docs: bool,
        has_image_scope: bool,
        defer_heavy: bool,
    ) -> bool {
        let Ok(conn) = lumen::open_read(&self.db_path) else {
            return false;
        };
        if has_docs {
            let content_pending = conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM content_job WHERE stamp IS NULL)",
                    [],
                    |row| row.get::<_, bool>(0),
                )
                .unwrap_or(false);
            if content_pending {
                return true;
            }
        }
        if defer_heavy {
            return false;
        }
        let embed_cfg = self.current_embedding_config();
        if has_docs && embed_cfg.enabled {
            let semantic_pending =
                if crate::settings::normalize_embedding_backend(&embed_cfg.backend)
                    == "local_openai"
                {
                    let trimmed_model = embed_cfg.local_openai_model.trim();
                    let policy = LocalHttpPolicy::from_allow_lan(embed_cfg.allow_lan_http);
                    if trimmed_model.is_empty()
                        || lumen::validate_local_http_url_syntax(
                            &embed_cfg.local_openai_url,
                            policy,
                        )
                        .is_err()
                    {
                        false
                    } else {
                        lumen::local_openai_stored_coverage(&conn, trimmed_model)
                            .map(|c| c.pending && !c.limited)
                            .unwrap_or(false)
                    }
                } else {
                    lumen::gemma_coverage(&conn)
                        .map(|c| c.pending && !c.limited)
                        .unwrap_or(false)
                };
            if semantic_pending {
                return true;
            }
        }
        has_image_scope
            && lumen::image_coverage(&conn)
                .map(|c| c.pending && !c.limited)
                .unwrap_or(false)
    }

    fn run_single_pipeline_pass(
        &self,
        stop_worker: &AtomicBool,
        notifier: Option<&Arc<dyn Fn(EngineEvent) + Send + Sync>>,
    ) {
        let saved_scope = self.saved_scope();
        let has_docs = saved_scope.as_ref().is_some_and(|s| {
            s.documents && s.content_roots.as_ref().is_some_and(|r| !r.is_empty())
        });
        let has_image_scope = saved_scope.as_ref().is_some_and(|s| {
            s.documents
                && s.content_filter.enable_images
                && s.content_roots.as_ref().is_some_and(|r| !r.is_empty())
        });
        if !has_docs && !has_image_scope {
            return;
        }
        let should_abort = || {
            stop_worker.load(Ordering::Acquire)
                || self.reindexing.load(Ordering::Acquire)
                || self.indexing_paused.load(Ordering::Acquire)
        };

        if has_docs && !should_abort() {
            let _ = self.run_content_stage(stop_worker, notifier);
        }

        let embed_cfg = self.current_embedding_config();
        let defer_heavy = self.should_defer_heavy_work();
        let wants_semantic = embed_cfg.enabled && has_docs && !should_abort() && !defer_heavy;
        let wants_image = has_image_scope && !should_abort() && !defer_heavy;
        if !wants_semantic && !wants_image {
            return;
        }

        // Dedicated per-pass stop flag for heavy (semantic/image) stages so battery/Low Power
        // preemption (`handle_power_status_changed` or mid-batch `should_defer_heavy_work()`)
        // aborts heavy embedding immediately without setting `stop_worker` or discarding
        // a trailing `content_job` save queued in `st.pending`.
        let heavy_stop = Arc::new(AtomicBool::new(false));
        {
            let mut st = self
                .content_drain
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if should_abort() || self.should_defer_heavy_work() {
                return;
            }
            st.heavy_stop = Some(Arc::clone(&heavy_stop));
        }
        struct ClearHeavyStop<'a>(&'a EngineHandle);
        impl Drop for ClearHeavyStop<'_> {
            fn drop(&mut self) {
                if let Ok(mut st) = self.0.content_drain.state.lock() {
                    st.heavy_stop = None;
                }
            }
        }
        let _clear_heavy = ClearHeavyStop(self);

        if wants_semantic {
            if crate::settings::normalize_embedding_backend(&embed_cfg.backend) == "local_openai" {
                let trimmed_model = embed_cfg.local_openai_model.trim();
                let policy = LocalHttpPolicy::from_allow_lan(embed_cfg.allow_lan_http);
                if !trimmed_model.is_empty()
                    && lumen::validate_local_http_url(&embed_cfg.local_openai_url, policy).is_ok()
                {
                    let cfg =
                        LocalOpenAiConfig::new(embed_cfg.local_openai_url.trim(), trimmed_model)
                            .with_allow_lan_http(embed_cfg.allow_lan_http);
                    let _ = self.run_local_openai_embed_stage(&cfg, &heavy_stop, notifier);
                }
            } else if !self.gemma_stop_requested.load(Ordering::Acquire)
                && let Ok(model) = lumen::GemmaModel::installed(Some(&crate::paths::gemma_home()))
            {
                let st = model.install_status();
                if st.has_model && st.has_runtime {
                    match model.inspect(false) {
                        Ok(()) => {
                            let _ = self.run_gemma_embed_stage(&model, &heavy_stop, notifier);
                        }
                        Err(err) => {
                            if let Ok(mut state) = self.state.lock() {
                                state.semantic_error = Some(err.to_string());
                            }
                            self.emit_pipeline_update(notifier, true);
                        }
                    }
                }
            }
        }

        if wants_image
            && !should_abort()
            && !heavy_stop.load(Ordering::Acquire)
            && !self.gemma_stop_requested.load(Ordering::Acquire)
            && !self.should_defer_heavy_work()
            && let Ok(model) = lumen::GemmaModel::installed(Some(&crate::paths::gemma_home()))
        {
            let st = model.install_status();
            if st.has_model && st.has_projector && st.has_runtime && model.inspect(false).is_ok() {
                let projector = model.home().join("mmproj-embeddinggemma-2-Q8_0.gguf");
                let _ = self.run_image_embed_stage(&model, &projector, &heavy_stop, notifier);
            }
        }
    }

    /// Starts or coalesces the unified, resumable background pipeline:
    /// 1) `ContentBatch::stream` until pending == 0;
    /// 2) `EmbedBatch::stream` (Gemma or Local OpenAI) when enabled;
    /// 3) `ImageSearchSession::index_stream` when `enable_images` + projector available.
    ///
    /// When `throttle` is true, requests arriving during an active run or within the
    /// cooldown window are coalesced into a single trailing catch-up pass once the
    /// cooldown elapses, and the worker exits back to 0 idle threads when drained.
    pub fn maybe_start_background_index_pipeline(
        &self,
        notifier: Option<Arc<dyn Fn(EngineEvent) + Send + Sync>>,
        throttle: bool,
    ) {
        if !self.file_indexing_enabled()
            || !self.db_path.exists()
            || self.reindexing.load(Ordering::Acquire)
            || self.indexing_paused.load(Ordering::Acquire)
        {
            return;
        }
        let saved_scope = self.saved_scope();
        let has_docs = saved_scope.as_ref().is_some_and(|s| {
            s.documents && s.content_roots.as_ref().is_some_and(|r| !r.is_empty())
        });
        let has_image_scope = saved_scope.as_ref().is_some_and(|s| {
            s.documents
                && s.content_filter.enable_images
                && s.content_roots.as_ref().is_some_and(|r| !r.is_empty())
        });
        if !has_docs && !has_image_scope {
            return;
        }

        if throttle
            && !self.has_pending_pipeline_work(
                has_docs,
                has_image_scope,
                self.should_defer_heavy_work(),
            )
        {
            return;
        }

        // Fast path: if a worker is already active (running or parked in cooldown),
        // coalesce this request into its trailing-edge state without spawning a thread.
        {
            let mut st = self
                .content_drain
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if st.active {
                st.pending = true;
                if !throttle {
                    st.immediate = true;
                }
                if notifier.is_some() {
                    st.notifier = notifier;
                }
                if !throttle {
                    self.content_drain.condvar.notify_all();
                }
                return;
            }
        }

        // Slow path: acquire `thread` before `state` (strict lock order) to reap any
        // finished handle and spawn a single worker thread.
        let mut thread_guard = self
            .content_drain
            .thread
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if thread_guard.as_ref().is_some_and(|t| t.is_finished())
            && let Some(finished) = thread_guard.take()
        {
            let _ = finished.join();
        }
        let mut st = self
            .content_drain
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if st.active {
            st.pending = true;
            if !throttle {
                st.immediate = true;
            }
            if notifier.is_some() {
                st.notifier = notifier;
            }
            if !throttle {
                self.content_drain.condvar.notify_all();
            }
            return;
        }
        if let Some(prev) = thread_guard.take() {
            drop(st);
            let _ = prev.join();
            st = self
                .content_drain
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if st.active {
                st.pending = true;
                if !throttle {
                    st.immediate = true;
                }
                if notifier.is_some() {
                    st.notifier = notifier;
                }
                if !throttle {
                    self.content_drain.condvar.notify_all();
                }
                return;
            }
        }

        let stop = Arc::new(AtomicBool::new(false));
        let stop_worker = Arc::clone(&stop);
        let handle = self.clone();
        st.active = true;
        st.pending = true;
        if !throttle {
            st.immediate = true;
        }
        if notifier.is_some() {
            st.notifier = notifier;
        }
        st.stop = Some(stop);

        match std::thread::Builder::new()
            .name("lumen-win-content-drain".to_string())
            .spawn(move || {
                lumen::set_background_thread_priority();
                struct ClearPipelineFlags(EngineHandle);
                impl Drop for ClearPipelineFlags {
                    fn drop(&mut self) {
                        if let Ok(mut rt) = self.0.state.lock() {
                            rt.content_running = false;
                            rt.semantic_running = false;
                            rt.image_running = false;
                        }
                        if let Ok(mut st) = self.0.content_drain.state.lock() {
                            st.active = false;
                            st.pending = false;
                            st.immediate = false;
                            st.stop = None;
                            st.heavy_stop = None;
                        }
                    }
                }
                let _guard = ClearPipelineFlags(handle.clone());

                loop {
                    let (pass_notifier, is_immediate) = {
                        let mut st = handle
                            .content_drain
                            .state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        loop {
                            if stop_worker.load(Ordering::Acquire)
                                || handle.reindexing.load(Ordering::Acquire)
                                || handle.indexing_paused.load(Ordering::Acquire)
                            {
                                st.pending = false;
                                st.immediate = false;
                                st.active = false;
                                st.stop = None;
                                st.heavy_stop = None;
                                return;
                            }
                            if !st.pending {
                                st.active = false;
                                st.stop = None;
                                st.heavy_stop = None;
                                return;
                            }
                            if !st.immediate {
                                let cooldown = handle.content_drain_cooldown();
                                if let Some(last) = st.last_started {
                                    let elapsed = last.elapsed();
                                    if elapsed < cooldown {
                                        let wait = cooldown - elapsed;
                                        let (guard, _) = handle
                                            .content_drain
                                            .condvar
                                            .wait_timeout(st, wait)
                                            .unwrap_or_else(|e| e.into_inner());
                                        st = guard;
                                        continue;
                                    }
                                }
                            }
                            let immediate = st.immediate;
                            st.pending = false;
                            st.immediate = false;
                            st.last_started = Some(Instant::now());
                            break (st.notifier.clone(), immediate);
                        }
                    };

                    if !is_immediate {
                        let saved_scope = handle.saved_scope();
                        let has_docs = saved_scope.as_ref().is_some_and(|s| {
                            s.documents && s.content_roots.as_ref().is_some_and(|r| !r.is_empty())
                        });
                        let has_image_scope = saved_scope.as_ref().is_some_and(|s| {
                            s.documents
                                && s.content_filter.enable_images
                                && s.content_roots.as_ref().is_some_and(|r| !r.is_empty())
                        });
                        if !handle.has_pending_pipeline_work(
                            has_docs,
                            has_image_scope,
                            handle.should_defer_heavy_work(),
                        ) {
                            continue;
                        }
                    }

                    handle.run_single_pipeline_pass(&stop_worker, pass_notifier.as_ref());
                    let _ = handle.reload();
                    handle.emit_pipeline_update(pass_notifier.as_ref(), true);
                }
            }) {
            Ok(join) => {
                *thread_guard = Some(join);
            }
            Err(_) => {
                st.active = false;
                st.pending = false;
                st.immediate = false;
                st.stop = None;
                st.heavy_stop = None;
            }
        }
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    fn handle_watch_updated(&self, notifier: &Arc<dyn Fn(EngineEvent) + Send + Sync>) {
        let _ = self.reload();
        if let Ok(mut st) = self.state.lock() {
            st.watcher_state = "watching".to_string();
            st.watcher_error = None;
        }
        self.set_runtime_state(false, None);
        let _ = self.maybe_refresh_cached_status(false);
        self.maybe_start_background_index_pipeline(Some(Arc::clone(notifier)), true);
        notifier(EngineEvent::Updated);
    }

    #[cfg(windows)]
    fn run_windows_watch_loop(
        &self,
        stop: Arc<WatchStop>,
        notifier: Arc<dyn Fn(EngineEvent) + Send + Sync>,
    ) {
        if stop.is_stopped() || self.indexing_paused.load(Ordering::Acquire) {
            return;
        }
        if let Some(parent) = self.db_path.parent()
            && !parent.as_os_str().is_empty()
            && let Err(err) = fs::create_dir_all(parent)
        {
            if let Ok(mut st) = self.state.lock() {
                st.watcher_state = "error".to_string();
                st.watcher_error = Some(format!("Failed to prepare index directory: {err}"));
            }
            self.set_runtime_state(
                false,
                Some(format!("Failed to prepare index directory: {err}")),
            );
            let _ = self.refresh_cached_status();
            notifier(EngineEvent::ReindexFailed);
            return;
        }

        // Unified watch startup: subscribe FIRST (with ReadDirectoryChangesW readiness barrier),
        // then run either USN recovery, partial-build crash recovery, or initial MFT/Standard
        // baseline build inside one unified `watch_with_policy` lifecycle—eliminating duplicate
        // scans and double `Ready` notifications.
        let has_complete_index = lumen::index_is_complete(&self.db_path);
        let saved_scope = self.saved_scope();
        let (watch_scope, guarded_cache) = if has_complete_index && saved_scope.is_some() {
            (Scope::default(), true)
        } else if saved_scope.is_some() {
            // Incomplete/interrupted build with persisted scope: pass unspecified scope so
            // `watch_with_policy` reloads saved scope and repairs only incomplete volumes.
            (Scope::default(), false)
        } else {
            // Fresh install or crashed before scope was written: explicitly pass default_scope().
            (Self::default_scope(), false)
        };

        if !has_complete_index {
            if let Ok(mut st) = self.state.lock() {
                st.watcher_state = "scanning".to_string();
                st.watcher_error = None;
            }
            self.set_runtime_state(true, Some("Indexing local files...".to_string()));
            notifier(EngineEvent::Updated);
        } else {
            self.mark_watcher_starting();
        }

        let watch_progress = self.start_scan_progress_reporter(Some(Arc::clone(&notifier)));
        let policy = self.build_initial_index_policy();
        let stop_cb = Arc::clone(&stop);
        let result = lumen::watch_with_policy(
            &self.db_path,
            &watch_scope,
            watch_progress.as_ref(),
            guarded_cache,
            Some(Arc::clone(&stop)),
            policy,
            |event| {
                if stop_cb.is_stopped() {
                    return Ok(());
                }
                match event {
                    lumen::WatchEvent::Cached => {
                        let _ = self.reload();
                        let _ = self.refresh_cached_status();
                        notifier(EngineEvent::Updated);
                    }
                    lumen::WatchEvent::Ready => {
                        let _ = self.reload();
                        let _ = self.refresh_cached_scope_view();
                        self.apply_watcher_ready_state();
                        let _ = self.refresh_cached_status();
                        self.maybe_start_background_index_pipeline(
                            Some(Arc::clone(&notifier)),
                            false,
                        );
                        notifier(EngineEvent::Ready);
                    }
                    lumen::WatchEvent::Updated => {
                        self.handle_watch_updated(&notifier);
                    }
                }
                Ok(())
            },
        );
        drop(watch_progress);

        if let Err(err) = result
            && !stop.is_stopped()
        {
            let msg = format!("Background watcher stopped: {err}");
            if let Ok(mut st) = self.state.lock() {
                st.watcher_state = "error".to_string();
                st.watcher_error = Some(msg.clone());
                st.preserve_action_error = true;
                st.scan_progress = None;
            }
            self.set_runtime_state(false, Some(msg));
            let _ = self.refresh_cached_status();
            notifier(EngineEvent::ReindexFailed);
        }
    }

    /// Triggers an asynchronous reindex of the configured/default scope without blocking UI.
    pub fn trigger_reindex<F>(&self, on_event: F)
    where
        F: Fn(EngineEvent) + Send + Sync + 'static,
    {
        if !self.file_indexing_enabled() {
            return;
        }
        if self
            .reindexing
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }

        struct ResetFlag(Arc<AtomicBool>);
        impl Drop for ResetFlag {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }

        let handle = self.clone();
        let reset = ResetFlag(Arc::clone(&self.reindexing));
        let notifier: Arc<dyn Fn(EngineEvent) + Send + Sync> = Arc::new(on_event);
        self.record_notifier(&notifier);
        self.mark_reindex_preparing("Reindexing...");
        notifier(EngineEvent::Updated);
        let notifier_worker = Arc::clone(&notifier);

        if std::thread::Builder::new()
            .name("lumen-win-reindex".to_string())
            .spawn(move || {
                lumen::set_background_thread_priority();
                let mut _reset = Some(reset);
                let write_guard = handle.write_lock.lock().unwrap_or_else(|e| e.into_inner());
                handle.pause_watcher();

                if let Some(parent) = handle.db_path.parent()
                    && !parent.as_os_str().is_empty()
                    && let Err(err) = fs::create_dir_all(parent)
                {
                    let msg = format!("Reindex failed: {err}");
                    if let Ok(mut st) = handle.state.lock() {
                        st.watcher_state = "error".to_string();
                        st.watcher_error = Some(msg.clone());
                        st.preserve_action_error = true;
                        st.scan_progress = None;
                    }
                    handle.set_runtime_state(false, Some(msg));
                    let _ = handle.refresh_cached_status();
                    handle.resume_watcher();
                    drop(write_guard);
                    drop(_reset.take());
                    notifier_worker(EngineEvent::ReindexFailed);
                    return;
                }

                let mut scope = handle.saved_scope().unwrap_or_else(Self::default_scope);
                let empty_content = Vec::new();
                let content_slice = scope.content_roots.as_deref().unwrap_or(&empty_content);
                let (norm_roots, norm_allow) = normalize_scope_roots_and_allow(
                    scope.roots.clone(),
                    scope.allow.clone(),
                    content_slice,
                    &Self::default_scope().roots,
                    lumen::is_external_path,
                );
                scope.roots = norm_roots;
                scope.allow = norm_allow;

                let progress =
                    handle.start_scan_progress_reporter(Some(Arc::clone(&notifier_worker)));
                let policy = handle.build_initial_index_policy();
                let scan_res = lumen::scan_with_policy(
                    &handle.db_path,
                    &scope,
                    progress.as_ref(),
                    None,
                    &policy,
                );
                drop(progress);
                if scan_res.is_ok() && scope.documents && scope.content_roots.is_some() {
                    let _ = lumen::index_content(&handle.db_path, 64);
                }
                match scan_res {
                    Ok(_) => {
                        let _ = handle.reload();
                        handle.invalidate_slow_session();
                        let _ = handle.refresh_cached_scope_view();
                        if let Ok(mut st) = handle.state.lock() {
                            st.watcher_state = if handle.indexing_paused.load(Ordering::Acquire) {
                                "paused".to_string()
                            } else if st.watch_started {
                                "watching".to_string()
                            } else {
                                "idle".to_string()
                            };
                            st.watcher_error = None;
                            st.preserve_action_error = false;
                        }
                        handle.set_runtime_state(false, None);
                        let _ = handle.refresh_cached_status();
                        handle.resume_watcher();
                        drop(write_guard);
                        drop(_reset.take());
                        handle.maybe_start_background_index_pipeline(
                            Some(Arc::clone(&notifier_worker)),
                            false,
                        );
                        notifier_worker(EngineEvent::Ready);
                    }
                    Err(err) => {
                        let msg = localize_index_error(&err.to_string(), false);
                        if let Ok(mut st) = handle.state.lock() {
                            st.watcher_state = "error".to_string();
                            st.watcher_error = Some(msg.clone());
                            st.preserve_action_error = true;
                            st.scan_progress = None;
                        }
                        handle.set_runtime_state(false, Some(msg));
                        let _ = handle.refresh_cached_status();
                        handle.resume_watcher();
                        drop(write_guard);
                        drop(_reset.take());
                        notifier_worker(EngineEvent::ReindexFailed);
                    }
                }
            })
            .is_err()
        {
            let msg = "Failed to spawn reindex worker".to_string();
            if let Ok(mut st) = self.state.lock() {
                st.watcher_state = "error".to_string();
                st.watcher_error = Some(msg.clone());
                st.preserve_action_error = true;
                st.scan_progress = None;
            }
            self.set_runtime_state(false, Some(msg));
            notifier(EngineEvent::ReindexFailed);
        }
    }

    fn saved_scope(&self) -> Option<Scope> {
        if !self.db_path.exists() {
            return None;
        }
        let conn = lumen::open_read(&self.db_path).ok()?;
        lumen::saved_index_scope(&conn).ok().flatten()
    }

    /// Returns the active persisted index scope (or default Windows/dev scope before first scan).
    pub fn current_scope_view(&self) -> IndexScopeView {
        let scope = self.saved_scope().unwrap_or_else(Self::default_scope);
        IndexScopeView {
            roots: paths_to_strings(&scope.roots),
            allow: paths_to_strings(&scope.allow),
            deny: paths_to_strings(&scope.deny),
            documents: scope.documents,
            content_roots: scope
                .content_roots
                .as_deref()
                .map(paths_to_strings)
                .unwrap_or_default(),
            image_ocr: scope.image_ocr,
            enable_images: scope.content_filter.enable_images,
            enable_code: scope.content_filter.enable_code,
            enable_pdf: scope.content_filter.enable_pdf,
            enable_docx: scope.content_filter.enable_docx,
            enable_text: scope.content_filter.enable_text,
            allow_extensions: scope.content_filter.allow_extensions,
            deny_extensions: scope.content_filter.deny_extensions,
            deny_folders: scope.content_filter.deny_folders,
            filename_deny_extensions: scope.filename_filter.deny_extensions,
            filename_deny_folders: scope.filename_filter.deny_folders,
        }
    }

    /// Returns the cached `IndexScopeView` without opening SQLite on every UI snapshot.
    pub fn cached_scope_view(&self) -> IndexScopeView {
        if let Ok(guard) = self.cached_scope_view.lock()
            && let Some(view) = guard.as_ref()
        {
            return view.clone();
        }
        self.refresh_cached_scope_view()
    }

    /// Reads the current persisted scope from SQLite once and updates the cached view.
    pub fn refresh_cached_scope_view(&self) -> IndexScopeView {
        let view = self.current_scope_view();
        if let Ok(mut guard) = self.cached_scope_view.lock() {
            *guard = Some(view.clone());
        }
        view
    }

    /// Returns `true` when `folder` is covered by the active indexed scope (`roots` / `allow`
    /// and not under `deny`). Used by Explorer Find-As-You-Type (`#174`) to choose between
    /// instant indexed search and a bounded unindexed local folder walk.
    pub fn is_path_in_indexed_scope(&self, folder: &Path) -> bool {
        if !self.file_indexing_enabled() {
            return false;
        }
        let view = self.cached_scope_view();
        let deny: Vec<PathBuf> = view.deny.iter().map(PathBuf::from).collect();
        if path_is_covered_by(&deny, folder) {
            return false;
        }
        let allow: Vec<PathBuf> = view.allow.iter().map(PathBuf::from).collect();
        if !allow.is_empty() {
            return path_is_covered_by(&allow, folder);
        }
        let roots: Vec<PathBuf> = view.roots.iter().map(PathBuf::from).collect();
        path_is_covered_by(&roots, folder)
    }

    /// Updates the index scope and triggers a background reindex using `lumen` APIs.
    pub fn apply_scope_and_reindex<F>(&self, scope: IndexScopeView, on_event: F) -> Result<()>
    where
        F: Fn(EngineEvent) + Send + Sync + 'static,
    {
        if self
            .reindexing
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            anyhow::bail!("Reindex already in progress");
        }

        struct ResetFlag(Arc<AtomicBool>);
        impl Drop for ResetFlag {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let reset = ResetFlag(Arc::clone(&self.reindexing));

        if let Some(parent) = self.db_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }

        let raw_roots = parse_scope_paths(&scope.roots);
        let raw_allow = parse_scope_paths(&scope.allow);
        let deny = parse_scope_paths(&scope.deny);
        let content_vec = parse_scope_paths(&scope.content_roots);
        let (roots, allow) = normalize_scope_roots_and_allow(
            raw_roots,
            raw_allow,
            &content_vec,
            &Self::default_scope().roots,
            lumen::is_external_path,
        );
        let documents = scope.documents || !content_vec.is_empty();
        let content_roots = if content_vec.is_empty() {
            None
        } else {
            Some(content_vec.clone())
        };
        let content_filter = content_filter_from_view(&scope);
        let filename_filter = filename_filter_from_view(&scope);
        let image_ocr = documents && scope.image_ocr;

        let new_scope = Scope {
            roots,
            allow,
            deny,
            documents,
            content_roots,
            image_ocr,
            content_filter,
            filename_filter,
            ..Scope::default()
        };

        let handle = self.clone();
        let notifier: Arc<dyn Fn(EngineEvent) + Send + Sync> = Arc::new(on_event);
        self.record_notifier(&notifier);
        self.mark_reindex_preparing("Applying index scope...");
        notifier(EngineEvent::Updated);
        std::thread::Builder::new()
            .name("lumen-win-scope-reindex".to_string())
            .spawn(move || {
                lumen::set_background_thread_priority();
                let mut _reset = Some(reset);
                let write_guard = handle.write_lock.lock().unwrap_or_else(|e| e.into_inner());
                handle.pause_watcher();

                let same_name_scope = handle.saved_scope().is_some_and(|prior| {
                    prior.roots == new_scope.roots
                        && prior.allow == new_scope.allow
                        && prior.deny == new_scope.deny
                        && prior.filename_filter == new_scope.filename_filter
                });
                let result: Result<()> = if lumen::index_is_complete(&handle.db_path)
                    && same_name_scope
                    && (!new_scope.documents || new_scope.content_roots.is_some())
                {
                    let target_content_roots = if new_scope.documents {
                        content_vec
                    } else {
                        Vec::new()
                    };
                    lumen::apply_content_scope_with_filter(
                        &handle.db_path,
                        target_content_roots,
                        false,
                        new_scope.image_ocr,
                        Some(new_scope.content_filter.clone()),
                    )
                    .map(|_| ())
                } else {
                    let progress = handle.start_scan_progress_reporter(Some(Arc::clone(&notifier)));
                    let policy = handle.build_initial_index_policy();
                    let scan_res = lumen::scan_with_policy(
                        &handle.db_path,
                        &new_scope,
                        progress.as_ref(),
                        None,
                        &policy,
                    )
                    .map(|_| ());
                    drop(progress);
                    scan_res
                };

                if result.is_ok() && new_scope.documents && new_scope.content_roots.is_some() {
                    let _ = lumen::index_content(&handle.db_path, 64);
                }

                match result {
                    Ok(()) => {
                        let _ = handle.reload();
                        handle.invalidate_slow_session();
                        let _ = handle.refresh_cached_scope_view();
                        if let Ok(mut st) = handle.state.lock() {
                            st.watcher_state = if handle.indexing_paused.load(Ordering::Acquire) {
                                "paused".to_string()
                            } else if st.watch_started {
                                "watching".to_string()
                            } else {
                                "idle".to_string()
                            };
                            st.watcher_error = None;
                            st.preserve_action_error = false;
                        }
                        handle.set_runtime_state(false, None);
                        let _ = handle.refresh_cached_status();
                        handle.resume_watcher();
                        drop(write_guard);
                        drop(_reset.take());
                        handle.maybe_start_background_index_pipeline(
                            Some(Arc::clone(&notifier)),
                            false,
                        );
                        notifier(EngineEvent::Ready);
                    }
                    Err(err) => {
                        let msg = localize_index_error(&err.to_string(), false);
                        if let Ok(mut st) = handle.state.lock() {
                            st.watcher_state = "error".to_string();
                            st.watcher_error = Some(msg.clone());
                            st.preserve_action_error = true;
                            st.scan_progress = None;
                        }
                        handle.set_runtime_state(false, Some(msg));
                        let _ = handle.refresh_cached_status();
                        handle.resume_watcher();
                        drop(write_guard);
                        drop(_reset.take());
                        notifier(EngineEvent::ReindexFailed);
                    }
                }
            })?;
        Ok(())
    }

    /// Lists removable and network volumes known to `lumen`.
    pub fn list_external_volumes(&self) -> Vec<ExternalVolumeView> {
        #[derive(Deserialize)]
        struct RawVolumeStatus {
            uuid: String,
            path: PathBuf,
            #[serde(default)]
            kind: String,
            #[serde(default)]
            protocol: Option<String>,
            #[serde(default)]
            available: bool,
            #[serde(default)]
            indexed: bool,
            #[serde(default)]
            needs_refresh: bool,
        }

        lumen::volumes(&self.db_path)
            .into_iter()
            .filter_map(|vol| {
                let value = serde_json::to_value(&vol).ok()?;
                let raw: RawVolumeStatus = serde_json::from_value(value).ok()?;
                let path_str = raw.path.to_string_lossy().into_owned();
                let name = raw
                    .path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .filter(|n| !n.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| path_str.clone());
                Some(ExternalVolumeView {
                    id: raw.uuid,
                    name,
                    path: path_str,
                    kind: raw.kind,
                    protocol_badge: raw.protocol.map(|p| p.to_ascii_uppercase()),
                    available: raw.available,
                    indexed: raw.indexed,
                    needs_refresh: raw.needs_refresh,
                })
            })
            .collect()
    }

    /// Indexes an external or network volume root in a background thread.
    pub fn index_external_volume<F>(&self, root: PathBuf, on_event: F)
    where
        F: Fn(EngineEvent) + Send + Sync + 'static,
    {
        let handle = self.clone();
        let notifier = Arc::new(on_event);
        let notifier_worker = Arc::clone(&notifier);
        if std::thread::Builder::new()
            .name("lumen-win-volume-index".to_string())
            .spawn(move || {
                lumen::set_background_thread_priority();
                handle.set_runtime_state(
                    true,
                    Some(format!("Indexing volume {}...", root.display())),
                );
                notifier_worker(EngineEvent::Updated);
                match lumen::index_volume(&handle.db_path, &root, None, None) {
                    Ok(_) => {
                        let _ = handle.reload();
                        if let Ok(mut st) = handle.state.lock() {
                            st.preserve_action_error = false;
                            st.watcher_error = None;
                        }
                        handle.set_runtime_state(false, None);
                        let _ = handle.refresh_cached_status();
                        notifier_worker(EngineEvent::Ready);
                    }
                    Err(err) => {
                        let msg = localize_index_error(&err.to_string(), false);
                        if let Ok(mut st) = handle.state.lock() {
                            st.watcher_state = "error".to_string();
                            st.watcher_error = Some(msg.clone());
                            st.preserve_action_error = true;
                            st.scan_progress = None;
                        }
                        handle.set_runtime_state(false, Some(msg));
                        let _ = handle.refresh_cached_status();
                        notifier_worker(EngineEvent::ReindexFailed);
                    }
                }
            })
            .is_err()
        {
            let msg = "Failed to spawn volume index worker".to_string();
            if let Ok(mut st) = self.state.lock() {
                st.watcher_state = "error".to_string();
                st.watcher_error = Some(msg.clone());
                st.preserve_action_error = true;
                st.scan_progress = None;
            }
            self.set_runtime_state(false, Some(msg));
            notifier(EngineEvent::ReindexFailed);
        }
    }

    /// Retires and forgets the sidecar index bound to `root` (or matching volume UUID).
    pub fn forget_external_volume(&self, root: &Path) -> Result<()> {
        let needle = normalize_volume_cmp(&root.to_string_lossy());
        let volumes = self.list_external_volumes();
        let target = volumes
            .into_iter()
            .find(|v| normalize_volume_cmp(&v.path) == needle || v.id.eq_ignore_ascii_case(&needle))
            .ok_or_else(|| anyhow::anyhow!("External volume not found: {}", root.display()))?;

        lumen::forget_volume(&self.db_path, &target.id)?;
        let _ = self.reload();
        let _ = self.refresh_cached_status();
        Ok(())
    }

    /// Diagnoses filename, content, and semantic indexing coverage for `path`.
    pub fn diagnose_file(&self, path: &Path) -> FileDiagnosisView {
        if path.as_os_str().is_empty() {
            return FileDiagnosisView {
                path: String::new(),
                name: "unknown".to_string(),
                text: "unknown".to_string(),
                semantic: "unknown".to_string(),
                error: Some("Path cannot be empty".to_string()),
            };
        }
        let diag = lumen::diagnose(&self.db_path, path);
        FileDiagnosisView {
            path: path.to_string_lossy().into_owned(),
            name: diagnose_reason_code(diag.name),
            text: diagnose_reason_code(diag.text),
            semantic: diagnose_reason_code(diag.semantic),
            error: None,
        }
    }

    fn compute_battery_status(
        &self,
        view: &IndexStatusView,
        indexing_paused: bool,
        embed_enabled: bool,
    ) -> (bool, bool) {
        let on_battery = self.is_on_battery_power();
        let low_power = self.is_low_power_mode();
        let allow_heavy = self.allow_heavy_on_battery.load(Ordering::Acquire);
        let semantic_deferred = embed_enabled
            && (view
                .semantic_coverage
                .as_ref()
                .is_some_and(|s| s.pending && !s.limited)
                || view
                    .content_coverage
                    .as_ref()
                    .is_some_and(|c| c.pending > 0 || c.running));
        let image_deferred = view
            .image_coverage
            .as_ref()
            .is_some_and(|i| i.pending && !i.limited);
        let battery_paused = on_battery
            && !low_power
            && !allow_heavy
            && !indexing_paused
            && (semantic_deferred || image_deferred);
        (battery_paused, allow_heavy)
    }

    fn sync_runtime_to_cached_status(&self) {
        let enabled = self.file_indexing_enabled();
        let rt = match self.state.lock() {
            Ok(st) => st.clone(),
            Err(_) => return,
        };
        let paused = self.indexing_paused.load(Ordering::Acquire);
        let embed_enabled = self.current_embedding_config().enabled;
        if let Ok(mut cached) = self.cached_status_view.lock()
            && let Some(ref mut view) = *cached
        {
            Self::merge_runtime_into_status(view, &rt, paused, enabled);
            if enabled {
                let (battery_paused, allow_heavy) =
                    self.compute_battery_status(view, paused, embed_enabled);
                view.battery_paused = battery_paused;
                view.allow_heavy_on_battery = allow_heavy;
            } else {
                view.battery_paused = false;
                view.allow_heavy_on_battery = false;
            }
        }
    }

    fn merge_runtime_into_status(
        view: &mut IndexStatusView,
        rt: &EngineRuntimeState,
        indexing_paused: bool,
        file_indexing_enabled: bool,
    ) {
        view.file_indexing_enabled = file_indexing_enabled;
        if !file_indexing_enabled {
            view.ready = false;
            view.indexing = false;
            view.message = None;
            view.watcher_state = "disabled".to_string();
            view.watcher_error = None;
            view.indexing_paused = false;
            view.battery_paused = false;
            view.scan_progress = None;
            return;
        }
        view.indexing = rt.indexing;
        view.message = if view.ready {
            rt.message.clone()
        } else {
            rt.message
                .clone()
                .or_else(|| Some("Index not built yet".to_string()))
        };
        view.watcher_state = rt.watcher_state.clone();
        view.watcher_error = rt.watcher_error.clone();
        view.indexing_paused = indexing_paused;
        view.scan_progress = rt.scan_progress.clone();
        if let Some(ref mut cov) = view.content_coverage {
            cov.running = rt.content_running;
            cov.paused = indexing_paused;
            cov.failed = rt.content_failed;
            cov.error = rt.content_error.clone();
        }
        if let Some(ref mut sem) = view.semantic_coverage {
            sem.running = rt.semantic_running;
            sem.paused = indexing_paused;
            sem.error = rt.semantic_error.clone();
        }
        if let Some(ref mut img) = view.image_coverage {
            img.running = rt.image_running;
        }
    }

    fn mark_reindex_preparing(&self, message: &str) {
        if let Ok(mut st) = self.state.lock() {
            st.indexing = true;
            st.message = Some(message.to_string());
            st.watcher_state = "scanning".to_string();
            st.watcher_error = None;
            st.preserve_action_error = false;
            st.scan_progress = Some(ScanProgressView {
                phase: "preparing".to_string(),
                processed: 0,
                total: None,
                elapsed_ms: 0,
                eta_ms: None,
            });
        }
        self.sync_runtime_to_cached_status();
    }

    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    fn mark_watcher_starting(&self) {
        if let Ok(mut st) = self.state.lock()
            && !st.preserve_action_error
        {
            st.watcher_state = "watching".to_string();
            st.watcher_error = None;
        }
        self.sync_runtime_to_cached_status();
    }

    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    fn apply_watcher_ready_state(&self) {
        let preserved = if let Ok(mut st) = self.state.lock() {
            if st.preserve_action_error {
                true
            } else {
                st.watcher_state = "watching".to_string();
                st.watcher_error = None;
                false
            }
        } else {
            false
        };
        if preserved {
            self.sync_runtime_to_cached_status();
        } else {
            self.set_runtime_state(false, None);
        }
    }

    fn set_runtime_state(&self, indexing: bool, message: Option<String>) {
        if let Ok(mut st) = self.state.lock() {
            st.indexing = indexing;
            st.message = message;
        }
        self.sync_runtime_to_cached_status();
    }

    pub fn search(&self, query: &str, mode: Mode, limit: usize) -> Result<Vec<Hit>> {
        if !self.file_indexing_enabled() {
            return Ok(Vec::new());
        }
        let mut guard = self
            .session
            .lock()
            .map_err(|_| anyhow::anyhow!("search session lock poisoned"))?;
        let Some(session) = guard.as_mut() else {
            return Ok(Vec::new());
        };
        session.search(query, mode, limit)
    }

    pub fn recent_files(&self, limit: usize) -> Vec<Hit> {
        if !self.file_indexing_enabled() {
            return Vec::new();
        }
        let Ok(mut guard) = self.session.try_lock() else {
            return Vec::new();
        };
        let Some(session) = guard.as_mut() else {
            return Vec::new();
        };
        session.recent_files(limit).unwrap_or_default()
    }

    pub fn recent_files_if_ready(&self, limit: usize) -> Option<Vec<Hit>> {
        if !self.file_indexing_enabled() {
            return None;
        }
        let mut guard = self.session.try_lock().ok()?;
        let session = guard.as_mut()?;
        session.recent_files_if_ready(limit).ok().flatten()
    }

    /// Runs `Mode::Text` / SQLite lexical search on a dedicated read-only `SearchSession`
    /// opened without `NameFast` (`open_with_names(..., false)`), so background Lane 2 queries
    /// never contend on `self.session` locked by Lane 1 keystrokes.
    pub fn search_lane_slow(&self, query: &str, mode: Mode, limit: usize) -> Result<Vec<Hit>> {
        if !self.file_indexing_enabled() || !self.db_path.exists() {
            return Ok(Vec::new());
        }
        let mut guard = self
            .slow_session
            .lock()
            .map_err(|_| anyhow::anyhow!("slow search session lock poisoned"))?;
        if guard.is_none() {
            *guard = Some(SearchSession::open_with_names(&self.db_path, false)?);
        }
        let Some(session) = guard.as_mut() else {
            return Ok(Vec::new());
        };
        session.search(query, mode, limit)
    }

    /// Runs `Mode::Text` / SQLite lexical search on the dedicated slow `SearchSession`
    /// with a SQLite progress-handler cancellation check tied to `(generation, latest_gen)`
    /// so superseded scans abort mid-query in <1ms without locking or extra threads.
    pub fn search_lane_slow_cancellable(
        &self,
        query: &str,
        mode: Mode,
        limit: usize,
        generation: u64,
        latest_gen: &Arc<AtomicU64>,
    ) -> Result<Vec<Hit>> {
        if !self.file_indexing_enabled()
            || latest_gen.load(Ordering::Relaxed) != generation
            || !self.db_path.exists()
        {
            return Ok(Vec::new());
        }
        let mut guard = self
            .slow_session
            .lock()
            .map_err(|_| anyhow::anyhow!("slow search session lock poisoned"))?;
        if latest_gen.load(Ordering::Relaxed) != generation {
            return Ok(Vec::new());
        }
        if guard.is_none() {
            *guard = Some(SearchSession::open_with_names(&self.db_path, false)?);
        }
        let Some(session) = guard.as_mut() else {
            return Ok(Vec::new());
        };
        session.search_cancellable(query, mode, limit, generation, latest_gen)
    }

    /// Queries `pdf_page` + `document.body` to find the first 1-based matching PDF page for
    /// `query`, returning `None` when `query` is empty or no indexed PDF page matches.
    pub fn pdf_matched_page(&self, path: &str, query: Option<&str>) -> Option<usize> {
        let trimmed_path = path.trim();
        let raw_query = query.map(str::trim).filter(|q| !q.is_empty())?;
        if trimmed_path.is_empty() || !self.db_path.exists() {
            return None;
        }
        let words: Vec<String> = raw_query
            .split_whitespace()
            .map(|w| w.trim_matches(|c| matches!(c, '"' | '“' | '”')))
            .filter(|w| !w.is_empty())
            .map(|w| w.to_lowercase())
            .collect();
        if words.is_empty() {
            return None;
        }

        let conn = lumen::open_read(&self.db_path).ok()?;
        let has_pdf_page: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='pdf_page')",
                [],
                |r| r.get(0),
            )
            .ok()?;
        if !has_pdf_page {
            return None;
        }

        let doc_row: Option<(i64, String)> = conn
            .query_row(
                "SELECT d.id, d.body FROM item i JOIN document d ON d.id = i.id WHERE i.path = ?1 LIMIT 1",
                [trimmed_path],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()
            .or_else(|| {
                let lowered = trimmed_path.to_lowercase();
                conn.query_row(
                    "SELECT d.id, d.body FROM item i JOIN document d ON d.id = i.id WHERE lower(i.path) = ?1 LIMIT 1",
                    [lowered],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .ok()
            });
        let (doc_id, body) = doc_row?;

        let mut stmt = conn
            .prepare_cached(
                "SELECT page, start_byte, end_byte FROM pdf_page WHERE document_id = ?1 ORDER BY page ASC",
            )
            .ok()?;
        let spans = stmt
            .query_map([doc_id], |r| {
                Ok((
                    r.get::<_, u32>(0)?,
                    r.get::<_, u32>(1)? as usize,
                    r.get::<_, u32>(2)? as usize,
                ))
            })
            .ok()?;

        for span in spans {
            let Ok((page, start, end)) = span else {
                continue;
            };
            if let Some(slice) = body.get(start..end) {
                let lower_slice = slice.to_lowercase();
                if words.iter().all(|w| lower_slice.contains(w.as_str())) {
                    return Some((page as usize).max(1));
                }
            }
        }
        None
    }

    /// Reads `(embedded_chunks, image_vectors)` coverage from the SQLite database without spawning any runtime.
    pub fn gemma_coverage_counts(&self) -> (u64, u64) {
        if !self.db_path.exists() {
            return (0, 0);
        }
        let embed_cfg = self.current_embedding_config();
        let semantic_chunks =
            if crate::settings::normalize_embedding_backend(&embed_cfg.backend) == "local_openai" {
                self.local_openai_coverage_count_with_policy(
                    &embed_cfg.local_openai_url,
                    &embed_cfg.local_openai_model,
                    LocalHttpPolicy::from_allow_lan(embed_cfg.allow_lan_http),
                )
            } else {
                lumen::open_read(&self.db_path)
                    .ok()
                    .and_then(|conn| lumen::gemma_coverage(&conn).ok())
                    .map(|cov| u64::try_from(cov.embedded_chunks.max(0)).unwrap_or(0))
                    .unwrap_or(0)
            };
        let image_vectors = lumen::image_status(&self.db_path)
            .ok()
            .and_then(|st| serde_json::to_value(st).ok())
            .and_then(|val| val.get("vectors").and_then(|v| v.as_u64()))
            .unwrap_or(0);
        (semantic_chunks, image_vectors)
    }

    /// Returns `true` when the local Gemma model, projector, runtime, and indexed image vectors are ready.
    pub fn image_search_ready(&self) -> bool {
        if !self.file_indexing_enabled() || !self.db_path.exists() {
            return false;
        }
        let assets_ready = lumen::GemmaModel::installed(Some(&crate::paths::gemma_home()))
            .is_ok_and(|model| {
                let st = model.install_status();
                st.has_model && st.has_projector && st.has_runtime
            });
        if !assets_ready {
            return false;
        }
        lumen::has_image_vectors(&self.db_path).unwrap_or(false)
    }

    /// Returns `true` when the local Gemma text model + runtime assets are installed on disk.
    pub fn gemma_model_assets_ready(&self) -> bool {
        lumen::GemmaModel::installed(Some(&crate::paths::gemma_home())).is_ok_and(|model| {
            let st = model.install_status();
            st.has_model && st.has_runtime
        })
    }

    /// Returns `true` when clipboard image semantic search/indexing is ready (either global image
    /// search is ready OR image scope is enabled with model+projector+runtime present).
    pub fn clipboard_image_semantic_ready(&self) -> bool {
        if self.image_search_ready() {
            return true;
        }
        if !self.file_indexing_enabled() {
            return false;
        }
        let image_scope_enabled = self
            .saved_scope()
            .is_some_and(|s| s.documents && s.content_filter.enable_images);
        if !image_scope_enabled {
            return false;
        }
        lumen::GemmaModel::installed(Some(&crate::paths::gemma_home())).is_ok_and(|model| {
            let st = model.install_status();
            st.has_model && st.has_projector && st.has_runtime
        })
    }

    /// Runs zero-disk-I/O enriched clipboard search (`FileBody`, `SemanticText`, `SemanticImage`)
    /// reusing the existing `GemmaSearchSession` / `LocalOpenAi` session.
    ///
    /// When only `request.allow_file_body` is true (both semantic flags false), passes `None` for
    /// the session so ZERO model processes are spawned.
    pub fn search_clipboard_enriched(
        &self,
        vectors_db: &Path,
        request: &lumen::clipboard_index::ClipboardEnrichedRequest,
    ) -> Result<Vec<lumen_domain::clipboard_search::ClipboardSearchHit>> {
        if !request.allow_file_body && !request.allow_text_semantic && !request.allow_image_semantic
        {
            return Ok(Vec::new());
        }
        let index_db = (self.file_indexing_enabled() && self.db_path.exists())
            .then_some(self.db_path.as_path());
        let needs_session = request.allow_text_semantic || request.allow_image_semantic;
        let session: Option<Arc<GemmaSearchSession>> = if !needs_session {
            None
        } else {
            self.acquire_clipboard_semantic_session(
                request.allow_text_semantic,
                request.allow_image_semantic,
            )
        };
        lumen::clipboard_index::search_clipboard_enriched(
            index_db,
            vectors_db,
            session.as_deref(),
            request,
        )
    }

    fn acquire_clipboard_semantic_session(
        &self,
        allow_text_semantic: bool,
        allow_image_semantic: bool,
    ) -> Option<Arc<GemmaSearchSession>> {
        let embed_cfg = self.current_embedding_config();
        let use_local_openai = allow_text_semantic
            && crate::settings::normalize_embedding_backend(&embed_cfg.backend) == "local_openai"
            && !embed_cfg.local_openai_model.trim().is_empty();

        if use_local_openai {
            let policy = LocalHttpPolicy::from_allow_lan(embed_cfg.allow_lan_http);
            if lumen::validate_local_http_url(&embed_cfg.local_openai_url, policy).is_ok() {
                let cfg = LocalOpenAiConfig::new(
                    embed_cfg.local_openai_url.trim(),
                    embed_cfg.local_openai_model.trim(),
                )
                .with_allow_lan_http(embed_cfg.allow_lan_http);
                let mut guard = self.local_openai_session.lock().ok()?;
                let needs_open = guard
                    .as_ref()
                    .is_none_or(|(cached_cfg, _)| *cached_cfg != cfg);
                if needs_open {
                    let db = self.db_path.exists().then_some(self.db_path.as_path());
                    let gemma_home = crate::paths::gemma_home();
                    if let Ok(opened) = SemanticSearchSession::open_local_openai_for_clipboard(
                        db,
                        &cfg,
                        Some(gemma_home.as_path()),
                    ) {
                        *guard = Some((cfg, Arc::new(opened)));
                    }
                }
                if let Some((_, session)) = guard.as_ref() {
                    return Some(Arc::clone(session));
                }
            }
            if !allow_image_semantic {
                return None;
            }
        }

        if self.gemma_stop_requested.load(Ordering::Acquire) {
            return None;
        }
        let session = {
            let mut guard = self.gemma_session.lock().ok()?;
            if guard.is_none() {
                let model = lumen::GemmaModel::installed(Some(&crate::paths::gemma_home())).ok()?;
                let st = model.install_status();
                if !st.has_model || !st.has_runtime {
                    return None;
                }
                let db = self.db_path.exists().then_some(self.db_path.as_path());
                let opened = db
                    .and_then(|path| GemmaSearchSession::open(path, &model).ok())
                    .or_else(|| GemmaSearchSession::open_for_clipboard(db, &model).ok())?;
                *guard = Some(Arc::new(opened));
            }
            guard.as_ref().map(Arc::clone)
        };
        if session.is_some() {
            self.mark_gemma_used();
        }
        session
    }

    /// Background helper that embeds non-sensitive clipboard texts into `clipboard-vectors.sqlite`.
    pub fn index_clipboard_texts_background(
        &self,
        vectors_db: &Path,
        items: &[lumen::clipboard_index::ClipboardTextInput],
        max_batch: usize,
    ) -> Result<usize> {
        if items.is_empty()
            || max_batch == 0
            || !items
                .iter()
                .any(lumen::clipboard_index::is_text_eligible_for_embedding)
        {
            return Ok(0);
        }
        let embed_cfg = self.current_embedding_config();
        if !embed_cfg.enabled {
            return Ok(0);
        }
        if crate::settings::normalize_embedding_backend(&embed_cfg.backend) == "local_openai" {
            let policy = LocalHttpPolicy::from_allow_lan(embed_cfg.allow_lan_http);
            let trimmed_model = embed_cfg.local_openai_model.trim();
            if trimmed_model.is_empty()
                || lumen::validate_local_http_url(&embed_cfg.local_openai_url, policy).is_err()
            {
                return Ok(0);
            }
            let cfg = LocalOpenAiConfig::new(embed_cfg.local_openai_url.trim(), trimmed_model)
                .with_allow_lan_http(embed_cfg.allow_lan_http);
            return lumen::clipboard_index::index_clipboard_texts(
                vectors_db,
                items,
                lumen::clipboard_index::ClipboardEmbedBackend::LocalOpenAi(&cfg),
                max_batch,
            );
        }
        if self.gemma_stop_requested.load(Ordering::Acquire) {
            return Ok(0);
        }
        let _idx_guard = self
            .gemma_index_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.gemma_stop_requested.load(Ordering::Acquire) {
            return Ok(0);
        }
        let Ok(model) = lumen::GemmaModel::installed(Some(&crate::paths::gemma_home())) else {
            return Ok(0);
        };
        let st = model.install_status();
        if !st.has_model || !st.has_runtime {
            return Ok(0);
        }
        lumen::clipboard_index::index_clipboard_texts(
            vectors_db,
            items,
            lumen::clipboard_index::ClipboardEmbedBackend::Gemma(&model),
            max_batch,
        )
    }

    /// Background helper that embeds clipboard images into `clipboard-vectors.sqlite` and
    /// immediately drops the Gemma multimodal projector worker.
    pub fn index_clipboard_images_background(
        &self,
        vectors_db: &Path,
        items: &[lumen::clipboard_index::ClipboardImageInput],
        max_batch: usize,
    ) -> Result<usize> {
        if items.is_empty() || max_batch == 0 || self.gemma_stop_requested.load(Ordering::Acquire) {
            return Ok(0);
        }
        let _idx_guard = self
            .gemma_index_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if self.gemma_stop_requested.load(Ordering::Acquire) {
            return Ok(0);
        }
        let Ok(model) = lumen::GemmaModel::installed(Some(&crate::paths::gemma_home())) else {
            return Ok(0);
        };
        let st = model.install_status();
        if !st.has_model || !st.has_projector || !st.has_runtime {
            return Ok(0);
        }
        let projector = model.home().join("mmproj-embeddinggemma-2-Q8_0.gguf");
        lumen::clipboard_index::index_clipboard_images(
            vectors_db, items, &model, &projector, max_batch,
        )
    }

    /// Read-only coverage check against `clipboard-vectors.sqlite` (`<1ms`, never creates an
    /// absent DB file, zero model spawn).
    pub fn clipboard_vector_status(
        &self,
        vectors_db: &Path,
        text_candidates: &[lumen::clipboard_index::ClipboardVectorCandidate],
        image_candidates: &[lumen::clipboard_index::ClipboardVectorCandidate],
        check_images: bool,
    ) -> Result<lumen::clipboard_index::ClipboardVectorStatus> {
        let embed_cfg = self.current_embedding_config();
        let trimmed_model = embed_cfg.local_openai_model.trim();
        let matcher = if crate::settings::normalize_embedding_backend(&embed_cfg.backend)
            == "local_openai"
            && !trimmed_model.is_empty()
        {
            lumen::clipboard_index::TextModelMatcher::LocalOpenAiModel(trimmed_model)
        } else {
            lumen::clipboard_index::TextModelMatcher::Exact(lumen::GEMMA_MODEL_ID)
        };
        lumen::clipboard_index::clipboard_vector_status(
            vectors_db,
            text_candidates,
            image_candidates,
            Some(matcher),
            check_images,
        )
    }

    /// Returns `true` when Gemma/embedding background work has been asked to stop.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn is_gemma_stop_requested(&self) -> bool {
        self.gemma_stop_requested.load(Ordering::Acquire)
    }

    /// Atomically deletes cached clipboard vectors for `ids`.
    pub fn delete_clipboard_vectors(&self, vectors_db: &Path, ids: &[String]) -> Result<usize> {
        lumen::clipboard_index::delete_clips(vectors_db, ids)
    }

    /// Atomically prunes cached clipboard vectors whose IDs are not in `live_ids`.
    pub fn prune_clipboard_vectors(&self, vectors_db: &Path, live_ids: &[String]) -> Result<usize> {
        lumen::clipboard_index::prune_except(vectors_db, live_ids)
    }

    /// Atomically clears all cached clipboard vectors.
    pub fn clear_clipboard_vectors(&self, vectors_db: &Path) -> Result<usize> {
        lumen::clipboard_index::clear_vectors(vectors_db)
    }

    /// Returns `true` without blocking when `GemmaSearchSession` and its image matrix cache are warm.
    pub fn is_image_session_warm(&self) -> bool {
        self.gemma_session.try_lock().is_ok_and(|guard| {
            guard
                .as_deref()
                .is_some_and(GemmaSearchSession::is_images_warm)
        })
    }

    /// Returns `true` when text semantic search is indexed and model assets are present.
    pub fn is_gemma_semantic_searchable(&self) -> bool {
        if !self.file_indexing_enabled() || !self.db_path.exists() {
            return false;
        }
        let searchable = lumen::open_read(&self.db_path)
            .ok()
            .and_then(|conn| lumen::gemma_coverage(&conn).ok())
            .is_some_and(|cov| cov.searchable());
        if !searchable {
            return false;
        }
        lumen::GemmaModel::installed(Some(&crate::paths::gemma_home())).is_ok_and(|model| {
            let st = model.install_status();
            st.has_model && st.has_runtime
        })
    }

    /// Returns `true` without blocking if `GemmaSearchSession` is already open in memory.
    pub fn is_gemma_session_warm(&self) -> bool {
        self.gemma_session
            .try_lock()
            .is_ok_and(|guard| guard.is_some())
    }

    /// Lazily opens `GemmaSearchSession` in memory (and preloads image vectors when ready).
    pub fn warm_gemma_session(&self) -> Result<bool> {
        if !self.file_indexing_enabled()
            || !self.db_path.exists()
            || self.gemma_stop_requested.load(Ordering::Acquire)
        {
            return Ok(false);
        }
        let (session, has_images) = {
            let mut guard = self
                .gemma_session
                .lock()
                .map_err(|_| anyhow::anyhow!("gemma session lock poisoned"))?;
            if let Some(existing) = guard.as_ref() {
                (Arc::clone(existing), true)
            } else {
                let model = lumen::GemmaModel::installed(Some(&crate::paths::gemma_home()))?;
                let st = model.install_status();
                if !st.has_model || !st.has_runtime {
                    return Ok(false);
                }
                let has_text = lumen::open_read(&self.db_path)
                    .ok()
                    .and_then(|conn| lumen::gemma_coverage(&conn).ok())
                    .is_some_and(|cov| cov.searchable());
                let has_images =
                    st.has_projector && lumen::has_image_vectors(&self.db_path).unwrap_or(false);
                if !has_text && !has_images {
                    return Ok(false);
                }
                let session = Arc::new(GemmaSearchSession::open(&self.db_path, &model)?);
                *guard = Some(Arc::clone(&session));
                (session, has_images)
            }
        };
        if has_images {
            let _ = session.warm_images();
        }
        self.mark_gemma_used();
        Ok(true)
    }

    /// Runs semantic text search ONLY if `GemmaSearchSession` is already warm in memory (never cold-starts on keystrokes).
    pub fn try_search_semantic_cached(&self, query: &str, limit: usize) -> Option<Vec<Hit>> {
        let trimmed = query.trim();
        if !self.file_indexing_enabled()
            || !self.db_path.exists()
            || trimmed.is_empty()
            || !lumen::query_allows_semantic(trimmed)
        {
            return None;
        }
        let session = {
            let guard = self.gemma_session.try_lock().ok()?;
            Arc::clone(guard.as_ref()?)
        };
        match session.try_search_nonblocking(trimmed, limit)? {
            Ok(hits) => {
                self.mark_gemma_used();
                Some(hits)
            }
            Err(_) => {
                if let Ok(mut guard) = self.gemma_session.lock()
                    && guard.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, &session))
                {
                    *guard = None;
                    self.clear_gemma_used();
                }
                None
            }
        }
    }

    /// Runs semantic text search ONLY if the configured backend session (`"gemma"` or `"local_openai"`)
    /// is already warm in memory for that exact configuration (never blocks or connects on keystrokes).
    pub fn try_search_semantic_cached_with_config(
        &self,
        query: &str,
        limit: usize,
        backend: &str,
        local_url: &str,
        local_model: &str,
    ) -> Option<Vec<Hit>> {
        self.try_search_semantic_cached_with_config_and_policy(
            query,
            limit,
            backend,
            local_url,
            local_model,
            LocalHttpPolicy::LoopbackOnly,
        )
    }

    /// Runs cached semantic search under an explicit [`LocalHttpPolicy`] (zero DNS/blocking I/O).
    pub fn try_search_semantic_cached_with_config_and_policy(
        &self,
        query: &str,
        limit: usize,
        backend: &str,
        local_url: &str,
        local_model: &str,
        policy: LocalHttpPolicy,
    ) -> Option<Vec<Hit>> {
        if !self.file_indexing_enabled() {
            return None;
        }
        if crate::settings::normalize_embedding_backend(backend) != "local_openai" {
            return self.try_search_semantic_cached(query, limit);
        }
        let trimmed = query.trim();
        let trimmed_model = local_model.trim();
        if !self.file_indexing_enabled()
            || !self.db_path.exists()
            || trimmed.is_empty()
            || trimmed_model.is_empty()
            || !lumen::query_allows_semantic(trimmed)
            || lumen::validate_local_http_url_syntax(local_url, policy).is_err()
        {
            return None;
        }
        let cfg = LocalOpenAiConfig::new(local_url.trim(), trimmed_model)
            .with_allow_lan_http(policy.allows_private_lan());
        let session = {
            let guard = self.local_openai_session.try_lock().ok()?;
            let (cached_cfg, session) = guard.as_ref()?;
            if *cached_cfg != cfg {
                return None;
            }
            Arc::clone(session)
        };
        match session.try_search_nonblocking(trimmed, limit)? {
            Ok(hits) => Some(hits),
            Err(_) => {
                if let Ok(mut guard) = self.local_openai_session.lock()
                    && guard
                        .as_ref()
                        .is_some_and(|(_, cur)| Arc::ptr_eq(cur, &session))
                {
                    *guard = None;
                }
                None
            }
        }
    }

    /// Runs `img <query>` image search ONLY if `GemmaSearchSession` is already warm in memory.
    /// Returns `None` without blocking when cold or warming so keystroke handlers never stall the UI thread.
    pub fn try_search_images_cached(&self, query: &str, limit: usize) -> Option<Result<Vec<Hit>>> {
        let trimmed = query.trim();
        if !self.file_indexing_enabled()
            || !self.db_path.exists()
            || trimmed.is_empty()
            || !lumen::query_allows_semantic(trimmed)
        {
            return Some(Ok(Vec::new()));
        }
        let session = {
            let guard = self.gemma_session.try_lock().ok()?;
            Arc::clone(guard.as_ref()?)
        };
        let res = session.try_search_images_nonblocking(trimmed, limit)?;
        if res.is_err() {
            if let Ok(mut guard) = self.gemma_session.lock()
                && guard.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, &session))
            {
                *guard = None;
                self.clear_gemma_used();
            }
        } else {
            self.mark_gemma_used();
        }
        Some(res)
    }

    /// Lazily opens `GemmaSearchSession` when `img <query>` is invoked and queries indexed image vectors.
    pub fn search_images(&self, query: &str, limit: usize) -> Result<Vec<Hit>> {
        let trimmed = query.trim();
        if !self.file_indexing_enabled()
            || !self.db_path.exists()
            || self.gemma_stop_requested.load(Ordering::Acquire)
            || trimmed.is_empty()
            || !lumen::query_allows_semantic(trimmed)
        {
            return Ok(Vec::new());
        }
        let session = {
            let mut guard = self
                .gemma_session
                .lock()
                .map_err(|_| anyhow::anyhow!("gemma session lock poisoned"))?;
            if guard.is_none() {
                let model = lumen::GemmaModel::installed(Some(&crate::paths::gemma_home()))?;
                let st = model.install_status();
                if !st.has_model || !st.has_projector || !st.has_runtime {
                    return Ok(Vec::new());
                }
                if !lumen::has_image_vectors(&self.db_path).unwrap_or(false) {
                    return Ok(Vec::new());
                }
                let session = Arc::new(GemmaSearchSession::open(&self.db_path, &model)?);
                *guard = Some(session);
            }
            Arc::clone(guard.as_ref().expect("gemma session initialized"))
        };
        let res = session.search_images(trimmed, limit);
        if res.is_err() {
            if let Ok(mut guard) = self.gemma_session.lock()
                && guard.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, &session))
            {
                *guard = None;
                self.clear_gemma_used();
            }
        } else {
            self.mark_gemma_used();
        }
        res
    }

    /// Lazily opens `GemmaSearchSession` when semantic text search is enabled and indexed.
    pub fn search_semantic(&self, query: &str, limit: usize) -> Result<Vec<Hit>> {
        let trimmed = query.trim();
        if !self.file_indexing_enabled()
            || !self.db_path.exists()
            || self.gemma_stop_requested.load(Ordering::Acquire)
            || trimmed.is_empty()
            || !lumen::query_allows_semantic(trimmed)
        {
            return Ok(Vec::new());
        }
        let session = {
            let mut guard = self
                .gemma_session
                .lock()
                .map_err(|_| anyhow::anyhow!("gemma session lock poisoned"))?;
            if guard.is_none() {
                let conn = lumen::open_read(&self.db_path)?;
                let cov = lumen::gemma_coverage(&conn)?;
                if !cov.searchable() {
                    return Ok(Vec::new());
                }
                let model = lumen::GemmaModel::installed(Some(&crate::paths::gemma_home()))?;
                let st = model.install_status();
                if !st.has_model || !st.has_runtime {
                    return Ok(Vec::new());
                }
                let session = Arc::new(GemmaSearchSession::open(&self.db_path, &model)?);
                *guard = Some(session);
            }
            Arc::clone(guard.as_ref().expect("gemma session initialized"))
        };
        let res = session.search(trimmed, limit);
        if res.is_err() {
            if let Ok(mut guard) = self.gemma_session.lock()
                && guard.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, &session))
            {
                *guard = None;
                self.clear_gemma_used();
            }
        } else {
            self.mark_gemma_used();
        }
        res
    }

    /// Lazily opens and queries either built-in Gemma or loopback Local OpenAI semantic search.
    pub fn search_semantic_with_config(
        &self,
        query: &str,
        limit: usize,
        backend: &str,
        local_url: &str,
        local_model: &str,
    ) -> Result<Vec<Hit>> {
        self.search_semantic_with_config_and_policy(
            query,
            limit,
            backend,
            local_url,
            local_model,
            LocalHttpPolicy::LoopbackOnly,
        )
    }

    /// Lazily opens and queries either built-in Gemma or Local OpenAI semantic search under `policy`.
    pub fn search_semantic_with_config_and_policy(
        &self,
        query: &str,
        limit: usize,
        backend: &str,
        local_url: &str,
        local_model: &str,
        policy: LocalHttpPolicy,
    ) -> Result<Vec<Hit>> {
        if !self.file_indexing_enabled() {
            return Ok(Vec::new());
        }
        if crate::settings::normalize_embedding_backend(backend) != "local_openai" {
            return self.search_semantic(query, limit);
        }
        let trimmed = query.trim();
        if trimmed.is_empty() || !lumen::query_allows_semantic(trimmed) {
            return Ok(Vec::new());
        }
        lumen::validate_local_http_url(local_url, policy)?;
        let trimmed_model = local_model.trim();
        anyhow::ensure!(
            !trimmed_model.is_empty(),
            "local OpenAI embedding model must not be empty"
        );
        if !self.db_path.exists()
            || self.local_openai_coverage_count_with_policy(local_url, trimmed_model, policy) == 0
        {
            return Ok(Vec::new());
        }
        let cfg = LocalOpenAiConfig::new(local_url.trim(), trimmed_model)
            .with_allow_lan_http(policy.allows_private_lan());
        let session = {
            let mut guard = self
                .local_openai_session
                .lock()
                .map_err(|_| anyhow::anyhow!("local OpenAI session lock poisoned"))?;
            let needs_open = guard
                .as_ref()
                .is_none_or(|(cached_cfg, _)| *cached_cfg != cfg);
            if needs_open {
                let session = Arc::new(SemanticSearchSession::open_local_openai(
                    &self.db_path,
                    &cfg,
                    None,
                )?);
                *guard = Some((cfg, session));
            }
            Arc::clone(&guard.as_ref().expect("local OpenAI session initialized").1)
        };
        let res = session.search(trimmed, limit);
        if res.is_err()
            && let Ok(mut guard) = self.local_openai_session.lock()
            && guard
                .as_ref()
                .is_some_and(|(_, cur)| Arc::ptr_eq(cur, &session))
        {
            *guard = None;
        }
        res
    }

    /// Reads stored Local OpenAI text chunk coverage from SQLite without probing the network.
    pub fn local_openai_coverage_count(&self, url: &str, model: &str) -> u64 {
        self.local_openai_coverage_count_with_policy(url, model, LocalHttpPolicy::LoopbackOnly)
    }

    /// Reads stored Local OpenAI text chunk coverage from SQLite under `policy` without network I/O.
    pub fn local_openai_coverage_count_with_policy(
        &self,
        url: &str,
        model: &str,
        policy: LocalHttpPolicy,
    ) -> u64 {
        if !self.db_path.exists() {
            return 0;
        }
        let trimmed_model = model.trim();
        if trimmed_model.is_empty()
            || lumen::validate_local_http_url_syntax(url, policy).is_err()
            || lumen::local_openai::sanitize_model_name(trimmed_model).is_empty()
        {
            return 0;
        }
        let Ok(conn) = lumen::open_read(&self.db_path) else {
            return 0;
        };
        let Some((model_id, dims)) =
            resolve_stored_local_openai_model_from_db(&conn, trimmed_model)
        else {
            return 0;
        };
        lumen::local_openai_coverage(&conn, &model_id, dims)
            .ok()
            .map(|cov| u64::try_from(cov.embedded_chunks.max(0)).unwrap_or(0))
            .unwrap_or(0)
    }

    /// Drains pending content extraction and text/image embeddings for `"gemma"` or `"local_openai"`.
    pub fn run_embedding_index_now(
        &self,
        backend: &str,
        local_url: &str,
        local_model: &str,
    ) -> Result<(usize, usize)> {
        self.run_embedding_index_now_with_policy(
            backend,
            local_url,
            local_model,
            LocalHttpPolicy::LoopbackOnly,
        )
    }

    /// Drains pending content extraction and text/image embeddings under `policy`.
    pub fn run_embedding_index_now_with_policy(
        &self,
        backend: &str,
        local_url: &str,
        local_model: &str,
        policy: LocalHttpPolicy,
    ) -> Result<(usize, usize)> {
        if !self.file_indexing_enabled() {
            return Ok((0, 0));
        }
        if crate::settings::normalize_embedding_backend(backend) != "local_openai" {
            return self.run_gemma_index_now();
        }
        anyhow::ensure!(
            self.db_path.exists(),
            "Index database has not been created yet"
        );
        lumen::validate_local_http_url(local_url, policy)?;
        let trimmed_model = local_model.trim();
        anyhow::ensure!(
            !trimmed_model.is_empty(),
            "Local OpenAI embedding model must not be empty"
        );
        self.stop_content_drain();
        let cfg = LocalOpenAiConfig::new(local_url.trim(), trimmed_model)
            .with_allow_lan_http(policy.allows_private_lan());
        let notifier = self.current_notifier();

        let saved_scope = self.saved_scope();
        if saved_scope
            .as_ref()
            .is_some_and(|s| s.documents && s.content_roots.is_some())
        {
            let stop = AtomicBool::new(false);
            let _ = self.run_content_stage(&stop, notifier.as_ref());
        }

        let docs_enabled = lumen::open_read(&self.db_path)
            .and_then(|conn| lumen::gemma_coverage(&conn))
            .is_ok_and(|cov| cov.documents_enabled);
        anyhow::ensure!(
            docs_enabled,
            "Enable Document Indexing and select at least one content folder in Index settings first"
        );

        let stop = AtomicBool::new(false);
        let semantic_indexed = self.run_local_openai_embed_stage(&cfg, &stop, notifier.as_ref())?;

        let _ = self.reload();
        let _ = self.refresh_cached_status();
        Ok((semantic_indexed, 0))
    }

    /// Verifies local Gemma 2 assets and drains pending text semantic & image embedding batches.
    pub fn run_gemma_index_now(&self) -> Result<(usize, usize)> {
        anyhow::ensure!(
            self.db_path.exists(),
            "Index database has not been created yet"
        );
        // Preserve lock ordering with `begin_gemma_uninstall`: stop drain before `gemma_index_lock`.
        self.stop_content_drain();
        let _idx_guard = self
            .gemma_index_lock
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        anyhow::ensure!(
            !self.gemma_stop_requested.load(Ordering::Acquire),
            "Local model uninstall in progress"
        );
        let model = lumen::GemmaModel::installed(Some(&crate::paths::gemma_home()))?;
        model.inspect(false)?;
        let notifier = self.current_notifier();

        let saved_scope = self.saved_scope();
        if saved_scope
            .as_ref()
            .is_some_and(|s| s.documents && s.content_roots.is_some())
        {
            let stop = AtomicBool::new(false);
            let _ = self.run_content_stage(&stop, notifier.as_ref());
        }

        let cov = lumen::open_read(&self.db_path).and_then(|conn| lumen::gemma_coverage(&conn))?;
        let status = model.install_status();
        let has_image_scope = saved_scope.as_ref().is_some_and(|s| {
            s.documents
                && s.content_filter.enable_images
                && s.content_roots.as_ref().is_some_and(|r| !r.is_empty())
        });
        anyhow::ensure!(
            cov.documents_enabled || (status.has_projector && has_image_scope),
            "Enable Document Indexing and select at least one content folder in Index settings first"
        );

        let mut semantic_indexed = 0usize;
        if cov.documents_enabled {
            let stop = AtomicBool::new(false);
            semantic_indexed = self.run_gemma_embed_stage(&model, &stop, notifier.as_ref())?;
        }

        let mut images_indexed = 0usize;
        if status.has_projector && has_image_scope {
            let projector = model.home().join("mmproj-embeddinggemma-2-Q8_0.gguf");
            let stop = AtomicBool::new(false);
            images_indexed =
                self.run_image_embed_stage(&model, &projector, &stop, notifier.as_ref())?;
        }

        let _ = self.reload();
        let _ = self.refresh_cached_status();
        Ok((semantic_indexed, images_indexed))
    }

    fn build_status_from_session(
        session: Option<&SearchSession>,
        db_path: Option<&Path>,
        rt: &EngineRuntimeState,
        indexing_paused: bool,
        embed_cfg: &EmbeddingRuntimeConfig,
    ) -> IndexStatusView {
        let policy = LocalHttpPolicy::from_allow_lan(embed_cfg.allow_lan_http);
        let local_openai_cfg = if crate::settings::normalize_embedding_backend(&embed_cfg.backend)
            == "local_openai"
            && !embed_cfg.local_openai_model.trim().is_empty()
            && lumen::validate_local_http_url_syntax(&embed_cfg.local_openai_url, policy).is_ok()
        {
            Some(
                LocalOpenAiConfig::new(
                    embed_cfg.local_openai_url.trim(),
                    embed_cfg.local_openai_model.trim(),
                )
                .with_allow_lan_http(embed_cfg.allow_lan_http),
            )
        } else {
            None
        };

        let status_res = if let (Some(local_cfg), Some(path)) = (local_openai_cfg, db_path)
            && path.exists()
        {
            match lumen::open_read(path)
                .and_then(|conn| lumen::status_with_local_openai(&conn, &local_cfg))
            {
                Ok(val) => Some(Ok(val)),
                Err(_) => session.map(|s| s.status(false)),
            }
        } else {
            session.map(|s| s.status(false))
        };

        let Some(status_res) = status_res else {
            return IndexStatusView {
                ready: false,
                indexing: rt.indexing,
                total_items: 0,
                message: rt
                    .message
                    .clone()
                    .or_else(|| Some("Index not built yet".to_string())),
                watcher_state: rt.watcher_state.clone(),
                watcher_error: rt.watcher_error.clone(),
                indexing_paused,
                scan_progress: rt.scan_progress.clone(),
                ..IndexStatusView::default()
            };
        };

        match status_res {
            Ok(value) => {
                let u64_at = |obj: Option<&serde_json::Value>, key: &str| -> u64 {
                    obj.and_then(|v| v.get(key))
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0)
                };
                let bool_at = |obj: Option<&serde_json::Value>, key: &str| -> bool {
                    obj.and_then(|v| v.get(key))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
                };

                let total_items = u64_at(Some(&value), "items");
                let documents = u64_at(Some(&value), "documents");
                let placeholders = u64_at(Some(&value), "placeholders");
                let entries_unreadable = u64_at(Some(&value), "entries_unreadable");
                let unverified = u64_at(Some(&value), "unverified");
                let documents_not_read = u64_at(Some(&value), "documents_not_read");

                let content_obj = value.get("content");
                let content_coverage = Some(ContentCoverageView {
                    checked: u64_at(content_obj, "checked"),
                    total: u64_at(content_obj, "total"),
                    pending: u64_at(content_obj, "pending"),
                    running: rt.content_running,
                    paused: indexing_paused,
                    failed: rt.content_failed,
                    error: rt.content_error.clone(),
                });

                let gemma_obj = value.get("gemma");
                let backend_label =
                    if crate::settings::normalize_embedding_backend(&embed_cfg.backend)
                        == "local_openai"
                    {
                        let model = embed_cfg.local_openai_model.trim();
                        if model.is_empty() {
                            "Local OpenAI".to_string()
                        } else {
                            format!("Local OpenAI ({model})")
                        }
                    } else {
                        "EmbeddingGemma 2".to_string()
                    };
                let semantic_coverage = Some(SemanticCoverageView {
                    documents_enabled: bool_at(gemma_obj, "documents_enabled"),
                    embedded_chunks: u64_at(gemma_obj, "embedded_chunks"),
                    chunk_limit: u64_at(gemma_obj, "chunk_limit"),
                    pending: bool_at(gemma_obj, "pending"),
                    limited: bool_at(gemma_obj, "limited"),
                    skipped_chunks: u64_at(gemma_obj, "skipped_chunks"),
                    running: rt.semantic_running,
                    paused: indexing_paused,
                    backend_label,
                    error: rt.semantic_error.clone(),
                });

                let images_obj = value.get("images");
                let image_coverage = Some(ImageCoverageView {
                    vectors: u64_at(images_obj, "vectors"),
                    vector_limit: u64_at(images_obj, "vector_limit"),
                    pending: bool_at(images_obj, "pending"),
                    limited: bool_at(images_obj, "limited"),
                    running: rt.image_running,
                });

                let is_complete = db_path.is_none_or(lumen::index_is_complete);
                IndexStatusView {
                    file_indexing_enabled: true,
                    ready: is_complete,
                    indexing: rt.indexing,
                    total_items,
                    message: rt.message.clone(),
                    documents,
                    placeholders,
                    entries_unreadable,
                    unverified,
                    documents_not_read,
                    watcher_state: rt.watcher_state.clone(),
                    watcher_error: rt.watcher_error.clone(),
                    indexing_paused,
                    battery_paused: false,
                    allow_heavy_on_battery: false,
                    scan_progress: rt.scan_progress.clone(),
                    content_coverage,
                    semantic_coverage,
                    image_coverage,
                }
            }
            Err(err) => IndexStatusView {
                ready: false,
                indexing: rt.indexing,
                total_items: 0,
                message: Some(err.to_string()),
                watcher_state: rt.watcher_state.clone(),
                watcher_error: rt.watcher_error.clone(),
                indexing_paused,
                scan_progress: rt.scan_progress.clone(),
                ..IndexStatusView::default()
            },
        }
    }

    /// Returns the cached `IndexStatusView` without running SQLite aggregation queries on keystrokes.
    /// Populates the cache once if never populated yet, and overlays live runtime scan/pipeline state.
    pub fn cached_status(&self) -> IndexStatusView {
        let enabled = self.file_indexing_enabled();
        if !enabled {
            return Self::disabled_status_view();
        }
        if let Ok(cached) = self.cached_status_view.lock()
            && let Some(view) = cached.as_ref()
        {
            let mut merged = view.clone();
            drop(cached);
            let paused = self.indexing_paused.load(Ordering::Acquire);
            if let Ok(rt) = self.state.lock() {
                Self::merge_runtime_into_status(&mut merged, &rt, paused, enabled);
            } else {
                merged.file_indexing_enabled = enabled;
                merged.indexing_paused = paused;
            }
            return merged;
        }
        self.refresh_cached_status()
    }

    /// Queries SQLite once cleanly, updates the cached `IndexStatusView`, and returns it.
    pub fn refresh_cached_status(&self) -> IndexStatusView {
        if !self.file_indexing_enabled() {
            let view = Self::disabled_status_view();
            if let Ok(mut cached) = self.cached_status_view.lock() {
                *cached = Some(view.clone());
            }
            return view;
        }
        let rt = self.state.lock().map(|st| st.clone()).unwrap_or_default();
        let indexing_paused = self.indexing_paused.load(Ordering::Acquire);
        let embed_cfg = self.current_embedding_config();

        let mut view = match self.session.lock() {
            Ok(guard) => {
                if let Some(session) = guard.as_ref() {
                    Self::build_status_from_session(
                        Some(session),
                        Some(&self.db_path),
                        &rt,
                        indexing_paused,
                        &embed_cfg,
                    )
                } else if self.db_path.exists() {
                    match SearchSession::open_with_names(&self.db_path, false) {
                        Ok(session) => Self::build_status_from_session(
                            Some(&session),
                            Some(&self.db_path),
                            &rt,
                            indexing_paused,
                            &embed_cfg,
                        ),
                        Err(err) => IndexStatusView {
                            ready: false,
                            indexing: rt.indexing,
                            total_items: 0,
                            message: Some(err.to_string()),
                            watcher_state: rt.watcher_state.clone(),
                            watcher_error: rt.watcher_error.clone(),
                            indexing_paused,
                            scan_progress: rt.scan_progress.clone(),
                            ..IndexStatusView::default()
                        },
                    }
                } else {
                    Self::build_status_from_session(
                        None,
                        Some(&self.db_path),
                        &rt,
                        indexing_paused,
                        &embed_cfg,
                    )
                }
            }
            Err(_) => IndexStatusView {
                ready: false,
                indexing: rt.indexing,
                total_items: 0,
                message: Some("Search session unavailable".to_string()),
                watcher_state: rt.watcher_state.clone(),
                watcher_error: rt.watcher_error.clone(),
                indexing_paused,
                scan_progress: rt.scan_progress.clone(),
                ..IndexStatusView::default()
            },
        };

        let (battery_paused, allow_heavy) =
            self.compute_battery_status(&view, indexing_paused, embed_cfg.enabled);
        view.battery_paused = battery_paused;
        view.allow_heavy_on_battery = allow_heavy;

        if let Ok(mut cached) = self.cached_status_view.lock() {
            *cached = Some(view.clone());
        }
        if let Ok(mut ts) = self.last_status_refresh.lock() {
            *ts = Some(Instant::now());
        }
        view
    }

    pub fn status(&self) -> IndexStatusView {
        self.cached_status()
    }

    /// Returns a paragraph-aligned excerpt for `path`, reusing an idle session or opening a
    /// lightweight reader without spawning `NameFast`.
    pub fn excerpt(
        &self,
        path: &str,
        query: Option<&str>,
        snippet: Option<&str>,
        max_chars: usize,
    ) -> Option<String> {
        let trimmed = path.trim();
        if !self.file_indexing_enabled() || trimmed.is_empty() || !self.db_path.exists() {
            return None;
        }
        if let Ok(guard) = self.session.try_lock()
            && let Some(session) = guard.as_ref()
        {
            return session
                .excerpt(trimmed, query, snippet, max_chars)
                .ok()
                .flatten();
        }
        let session = SearchSession::open_with_names(&self.db_path, false).ok()?;
        session
            .excerpt(trimmed, query, snippet, max_chars)
            .ok()
            .flatten()
    }

    #[cfg(test)]
    pub fn has_loaded_session(&self) -> bool {
        self.session.lock().is_ok_and(|guard| guard.is_some())
    }

    #[cfg(test)]
    pub fn has_loaded_slow_session(&self) -> bool {
        self.slow_session.lock().is_ok_and(|guard| guard.is_some())
    }
}

#[cfg(windows)]
fn trim_current_process_working_set() {
    use windows::Win32::System::Memory::{
        SETPROCESSWORKINGSETSIZEEX_FLAGS, SetProcessWorkingSetSizeEx,
    };
    use windows::Win32::System::Threading::GetCurrentProcess;

    unsafe {
        let _ = SetProcessWorkingSetSizeEx(
            GetCurrentProcess(),
            usize::MAX,
            usize::MAX,
            SETPROCESSWORKINGSETSIZEEX_FLAGS(0),
        );
    }
}

#[cfg(not(windows))]
fn trim_current_process_working_set() {}

fn paths_to_strings(paths: &[PathBuf]) -> Vec<String> {
    paths
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

fn parse_scope_paths(raw: &[String]) -> Vec<PathBuf> {
    raw.iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect()
}

/// Returns `true` when `raw` names a Windows drive root (`C:`, `C:\`, `D:/`, `\\?\C:\`) or POSIX `/`.
pub fn is_volume_root_path_str(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.bytes().all(|b| b == b'/' || b == b'\\') {
        return true;
    }
    let bytes = trimmed.as_bytes();
    let rest = if bytes.len() >= 6
        && (bytes[0] == b'\\' || bytes[0] == b'/')
        && (bytes[1] == b'\\' || bytes[1] == b'/')
        && bytes[2] == b'?'
        && (bytes[3] == b'\\' || bytes[3] == b'/')
        && bytes[4].is_ascii_alphabetic()
        && bytes[5] == b':'
    {
        &bytes[4..]
    } else {
        bytes
    };
    rest.len() >= 2
        && rest[0].is_ascii_alphabetic()
        && rest[1] == b':'
        && rest[2..].iter().all(|&b| b == b'\\' || b == b'/')
}

/// Validates a draft `IndexScopeView` before dispatching a background scope reindex.
pub fn validate_scope_view(scope: &IndexScopeView, is_zh: bool) -> std::result::Result<(), String> {
    if scope
        .content_roots
        .iter()
        .any(|raw| is_volume_root_path_str(raw))
    {
        return Err(if is_zh {
            "正文内容目录不能直接选择整个盘符（如 C:\\ 或 D:\\），请选择具体的文档子文件夹（例如 D:\\文档）。"
                .to_string()
        } else {
            "Content folders cannot be a whole drive root (such as C:\\ or D:\\). Please choose a specific subfolder instead."
                .to_string()
        });
    }

    let raw_roots = parse_scope_paths(&scope.roots);
    let raw_allow = parse_scope_paths(&scope.allow);
    let content_vec = parse_scope_paths(&scope.content_roots);
    let (norm_roots, norm_allow) = normalize_scope_roots_and_allow(
        raw_roots.clone(),
        raw_allow.clone(),
        &content_vec,
        &EngineHandle::default_scope().roots,
        lumen::is_external_path,
    );
    let contains_volume = norm_roots
        .iter()
        .any(|p| is_volume_root_path_str(&p.to_string_lossy()))
        && (norm_allow.is_empty()
            || norm_allow
                .iter()
                .any(|p| is_volume_root_path_str(&p.to_string_lossy())));
    if scope.documents && content_vec.is_empty() && contains_volume {
        return Err(if is_zh {
            "启用「文档正文内容索引」并包含整个盘符（如 C:\\ 或 D:\\）时，请先在下方「内容目录」中添加具体的文档子文件夹，或先关闭文档正文内容索引。"
                .to_string()
        } else {
            "When document content indexing is enabled with a whole drive root (such as C:\\ or D:\\), add at least one specific subfolder under Content Folders below, or turn off document content indexing."
                .to_string()
        });
    }

    let effective_documents = scope.documents || !content_vec.is_empty();
    if scope.image_ocr && (!effective_documents || content_vec.is_empty()) {
        return Err(if is_zh {
            "开启离线图像文字识别（OCR）前，请先在「内容目录」中添加至少一个具体文件夹。"
                .to_string()
        } else {
            "Offline image OCR requires at least one specific subfolder in Content Folders."
                .to_string()
        });
    }

    for path in raw_roots
        .iter()
        .chain(raw_allow.iter())
        .chain(content_vec.iter())
    {
        if lumen::is_external_path(path) {
            let shown = path.display();
            return Err(if is_zh {
                format!(
                    "外置盘、移动硬盘或网络共享（{shown}）不能加入主索引目录，请到下方「外置卷」卡片中单独建立索引。"
                )
            } else {
                format!(
                    "External, removable, or network path ({shown}) cannot be added to primary scan roots. Please index it from the External Volumes section below."
                )
            });
        }
    }

    Ok(())
}

/// Converts raw core indexing errors into clear localized user-facing text without leaking CLI flags.
pub fn localize_index_error(raw: &str, is_zh: bool) -> String {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("choose a document folder below the volume root")
        || lower.contains("content folders cannot be a whole drive root")
    {
        return if is_zh {
            "正文内容目录不能直接选择整个盘符（如 C:\\ 或 D:\\），请选择具体的文档子文件夹（例如 D:\\文档）。"
                .to_string()
        } else {
            "Content folders cannot be a whole drive root (such as C:\\ or D:\\). Please choose a specific subfolder instead."
                .to_string()
        };
    }
    if lower.contains("document indexing requires an explicit folder")
        || lower.contains("--content-root")
        || lower.contains("when document content indexing is enabled with a whole drive root")
    {
        return if is_zh {
            "启用「文档正文内容索引」并包含整个盘符（如 C:\\ 或 D:\\）时，请先在下方「内容目录」中添加具体的文档子文件夹，或先关闭文档正文内容索引。"
                .to_string()
        } else {
            "When document content indexing is enabled with a whole drive root (such as C:\\ or D:\\), add at least one specific subfolder under Content Folders below, or turn off document content indexing."
                .to_string()
        };
    }
    if lower.contains("image ocr requires an explicit content folder")
        || lower.contains("offline image ocr requires at least one specific subfolder")
    {
        return if is_zh {
            "开启离线图像文字识别（OCR）前，请先在「内容目录」中添加至少一个具体文件夹。"
                .to_string()
        } else {
            "Offline image OCR requires at least one specific subfolder in Content Folders."
                .to_string()
        };
    }
    if lower.contains("external volumes require the explicit index-volume command")
        || lower.contains("cannot be added to primary scan roots")
    {
        return if is_zh {
            "外置盘、移动硬盘或网络共享不能加入主索引目录，请到下方「外置卷」卡片中单独建立索引。"
                .to_string()
        } else {
            "External, removable, or network volumes cannot be added to primary scan roots. Please index them from the External Volumes section below."
                .to_string()
        };
    }
    let cleaned = trimmed
        .replace("; pass --content-root", "")
        .replace("pass --content-root", "add a Content Folder")
        .replace("--content-root", "Content Folders");
    if cleaned.is_empty() {
        return if is_zh {
            "索引范围更新失败，请检查所选目录后重试。".to_string()
        } else {
            "Index update failed. Please check the selected folders and try again.".to_string()
        };
    }
    let detail = cleaned
        .strip_prefix("Scope update failed:")
        .or_else(|| cleaned.strip_prefix("Reindex failed:"))
        .or_else(|| cleaned.strip_prefix("Index update failed:"))
        .or_else(|| cleaned.strip_prefix("Volume index failed:"))
        .map(str::trim)
        .unwrap_or(&cleaned);
    if is_zh {
        format!("索引更新失败：{detail}")
    } else {
        format!("Index update failed: {detail}")
    }
}

pub(crate) fn path_is_covered_by(ancestors: &[PathBuf], candidate: &Path) -> bool {
    ancestors.iter().any(|ancestor| {
        let covered = candidate == ancestor || candidate.starts_with(ancestor);
        #[cfg(windows)]
        {
            if covered {
                return true;
            }
            let a = ancestor
                .to_string_lossy()
                .replace('/', "\\")
                .trim_end_matches('\\')
                .to_ascii_lowercase();
            let c = candidate
                .to_string_lossy()
                .replace('/', "\\")
                .trim_end_matches('\\')
                .to_ascii_lowercase();
            !a.is_empty()
                && (c == a
                    || c.strip_prefix(&a)
                        .is_some_and(|rest| rest.starts_with('\\')))
        }
        #[cfg(not(windows))]
        covered
    })
}

pub(crate) fn normalize_scope_roots_and_allow(
    roots: Vec<PathBuf>,
    mut allow: Vec<PathBuf>,
    content_roots: &[PathBuf],
    default_roots: &[PathBuf],
    is_external: fn(&Path) -> bool,
) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut out_roots = if roots.is_empty() {
        default_roots.to_vec()
    } else {
        roots
    };
    for path in &allow {
        if !is_external(path) && !path_is_covered_by(&out_roots, path) {
            out_roots.push(path.clone());
        }
    }
    for path in content_roots {
        if is_external(path) {
            continue;
        }
        if !path_is_covered_by(&out_roots, path) {
            out_roots.push(path.clone());
        }
        if !allow.is_empty() && !path_is_covered_by(&allow, path) {
            allow.push(path.clone());
        }
    }
    (out_roots, allow)
}

fn content_filter_from_view(scope: &IndexScopeView) -> lumen::ContentFilter {
    let clean_list = |items: &[String]| -> Vec<String> {
        items
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    };
    lumen::ContentFilter {
        enable_pdf: scope.enable_pdf,
        enable_docx: scope.enable_docx,
        enable_text: scope.enable_text,
        enable_images: scope.enable_images,
        enable_code: scope.enable_code,
        allow_extensions: clean_list(&scope.allow_extensions),
        deny_extensions: clean_list(&scope.deny_extensions),
        deny_folders: clean_list(&scope.deny_folders),
    }
}

fn filename_filter_from_view(scope: &IndexScopeView) -> lumen::FilenameFilter {
    lumen::FilenameFilter {
        deny_extensions: scope.filename_deny_extensions.clone(),
        deny_folders: scope.filename_deny_folders.clone(),
    }
    .normalized()
}

fn normalize_volume_cmp(raw: &str) -> String {
    let trimmed = raw.trim().replace('/', "\\");
    let stripped = trimmed.trim_end_matches('\\');
    if stripped.len() == 2 && stripped.as_bytes()[1] == b':' {
        format!("{stripped}\\").to_ascii_lowercase()
    } else if stripped.is_empty() && !trimmed.is_empty() {
        "\\".to_string()
    } else {
        stripped.to_ascii_lowercase()
    }
}

fn diagnose_reason_code(reason: DiagnoseReason) -> String {
    serde_json::to_value(reason)
        .ok()
        .and_then(|val| val.as_str().map(str::to_owned))
        .unwrap_or_else(|| "unknown".to_string())
}

/// Strictly validates a loopback Local OpenAI URL and model name, connects, and probes embedding dimensions.
pub fn test_local_openai_embedding(url: &str, model: &str) -> std::result::Result<usize, String> {
    test_local_openai_embedding_with_policy(url, model, LocalHttpPolicy::LoopbackOnly)
}

/// Validates a Local OpenAI URL and model name under `policy`, connects, and probes embedding dimensions.
pub fn test_local_openai_embedding_with_policy(
    url: &str,
    model: &str,
    policy: LocalHttpPolicy,
) -> std::result::Result<usize, String> {
    let trimmed_model = model.trim();
    if trimmed_model.is_empty() {
        return Err("Local OpenAI embedding model must not be empty".to_string());
    }
    lumen::validate_local_http_url(url, policy).map_err(|e| format!("{e:#}"))?;
    let cfg = LocalOpenAiConfig::new(url.trim(), trimmed_model)
        .with_allow_lan_http(policy.allows_private_lan());
    let worker = LocalOpenAiWorker::new(&cfg).map_err(|e| format!("{e:#}"))?;
    let (_model_id, dims) = worker.probe().map_err(|e| format!("{e:#}"))?;
    Ok(dims)
}

fn parse_prefixed_model_dims(model_id: &str, prefix: &str) -> Option<usize> {
    let suffix = model_id.strip_prefix(prefix)?;
    let dims: usize = suffix.parse().ok()?;
    (8..=4096).contains(&dims).then_some(dims)
}

fn resolve_stored_local_openai_model_from_db(
    conn: &rusqlite::Connection,
    model_name: &str,
) -> Option<(String, usize)> {
    let has_store: bool = conn
        .query_row(
            "SELECT count(*)=2 FROM sqlite_schema WHERE type='table' AND name IN ('semantic_vector','semantic_chunk')",
            [],
            |row| row.get(0),
        )
        .ok()?;
    if !has_store {
        return None;
    }
    let prefix = format!(
        "openai-local:{}@",
        lumen::local_openai::sanitize_model_name(model_name)
    );
    let mut upper = prefix.clone();
    upper.pop();
    upper.push('A');

    if let Ok(Some(model_id)) = conn.query_row(
        "SELECT model FROM semantic_vector_count WHERE model >= ?1 AND model < ?2 ORDER BY vectors DESC, model ASC LIMIT 1",
        rusqlite::params![&prefix, &upper],
        |row| row.get::<_, String>(0),
    )
    .map(Some)
    .or_else(|err| match err {
        rusqlite::Error::QueryReturnedNoRows => Ok(None),
        other => Err(other),
    }) && let Some(dims) = parse_prefixed_model_dims(&model_id, &prefix)
    {
        return Some((model_id, dims));
    }

    if let Ok(model_id) = conn.query_row(
        "SELECT model FROM semantic_vector WHERE model >= ?1 AND model < ?2 LIMIT 1",
        rusqlite::params![&prefix, &upper],
        |row| row.get::<_, String>(0),
    ) && let Some(dims) = parse_prefixed_model_dims(&model_id, &prefix)
    {
        return Some((model_id, dims));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDirGuard(PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn make_temp_dir(label: &str) -> TempDirGuard {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "lumen-win-engine-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp test dir");
        TempDirGuard(dir)
    }

    fn canonical_db_path(path: &Path) -> String {
        let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let text = canonical.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            format!(r"\\{rest}")
        } else if let Some(rest) = text.strip_prefix(r"\\?\") {
            rest.to_string()
        } else {
            text.into_owned()
        }
    }

    #[test]
    fn scans_temp_folder_and_queries_via_engine_handle() {
        let temp = make_temp_dir("scan-query");
        let root = temp.0.join("workspace");
        let sub = root.join("notes");
        fs::create_dir_all(&sub).expect("create notes dir");

        let budget = root.join("quarterly-budget-2026.md");
        let roadmap = sub.join("windows-roadmap.txt");
        fs::write(&budget, "# Q1 Budget\nRevenue forecast\n").expect("write budget file");
        fs::write(&roadmap, "Native launcher checklist\n").expect("write roadmap file");

        let db_path = temp.0.join("index.sqlite");
        let engine = EngineHandle::open(&db_path).expect("open nonexistent db handle");
        assert!(!engine.status().ready);
        assert!(engine.search("budget", Mode::Name, 10).unwrap().is_empty());

        let stats = engine
            .index_directory(&root, false)
            .expect("scan temp directory");
        assert!(
            stats.items >= 2,
            "expected >= 2 items scanned, got {stats:?}"
        );

        let status = engine.status();
        assert!(status.ready);
        assert!(!status.indexing);
        assert!(status.total_items >= 2);

        let hits = engine
            .search("budget", Mode::Name, 10)
            .expect("search budget");
        assert!(
            hits.iter().any(|h| h.name == "quarterly-budget-2026.md"),
            "expected budget hit, got {hits:?}"
        );

        let roadmap_hits = engine
            .search("roadmap", Mode::Name, 10)
            .expect("search roadmap");
        assert!(
            roadmap_hits.iter().any(|h| h.name == "windows-roadmap.txt"),
            "expected roadmap hit, got {roadmap_hits:?}"
        );
    }

    #[test]
    fn current_scope_view_diagnose_file_and_apply_scope_work_with_temp_db() {
        let temp = make_temp_dir("scope-diagnose");
        let root = temp.0.join("workspace");
        let allowed_dir = root.join("allowed");
        let other_dir = root.join("other");
        let denied_dir = root.join("denied");
        fs::create_dir_all(&allowed_dir).unwrap();
        fs::create_dir_all(&other_dir).unwrap();
        fs::create_dir_all(&denied_dir).unwrap();

        let indexed_file = allowed_dir.join("plan.txt");
        let missing_file = allowed_dir.join("missing.txt");
        let outside_file = other_dir.join("other.txt");
        let denied_file = denied_dir.join("secret.txt");
        fs::write(&indexed_file, "Phase 3 scope test\n").unwrap();
        fs::write(&outside_file, "Outside allowlist\n").unwrap();
        fs::write(&denied_file, "Denied dir\n").unwrap();

        let db_path = temp.0.join("index.sqlite");
        let engine = EngineHandle::open(&db_path).expect("open handle");

        // Before initial scan, current_scope_view falls back cleanly to default_scope().
        let initial_scope = engine.current_scope_view();
        assert!(!initial_scope.roots.is_empty());
        assert!(!initial_scope.documents);

        // Apply custom scope and wait for background completion.
        let (tx, rx) = std::sync::mpsc::channel();
        engine
            .apply_scope_and_reindex(
                IndexScopeView {
                    roots: vec![root.to_string_lossy().into_owned()],
                    allow: vec![allowed_dir.to_string_lossy().into_owned()],
                    deny: vec![denied_dir.to_string_lossy().into_owned()],
                    documents: false,
                    content_roots: Vec::new(),
                    image_ocr: false,
                    enable_images: true,
                    ..IndexScopeView::default()
                },
                move |event| {
                    let _ = tx.send(event);
                },
            )
            .expect("apply scope and reindex");

        let mut saw_ready = false;
        while let Ok(evt) = rx.recv_timeout(std::time::Duration::from_secs(10)) {
            if evt == EngineEvent::Ready {
                saw_ready = true;
                break;
            }
            assert_ne!(evt, EngineEvent::ReindexFailed, "scope reindex failed");
        }
        assert!(
            saw_ready,
            "expected EngineEvent::Ready from apply_scope_and_reindex"
        );

        let saved_view = engine.current_scope_view();
        assert_eq!(saved_view.roots.len(), 1);
        assert_eq!(saved_view.allow.len(), 1);
        assert_eq!(saved_view.deny.len(), 1);
        assert!(!saved_view.documents);

        let diag_indexed = engine.diagnose_file(&indexed_file);
        assert_eq!(diag_indexed.name, "indexed");
        assert!(diag_indexed.error.is_none());

        let diag_missing = engine.diagnose_file(&missing_file);
        assert_eq!(diag_missing.name, "missing");

        let diag_outside = engine.diagnose_file(&outside_file);
        assert_eq!(diag_outside.name, "outside_scope");

        let diag_denied = engine.diagnose_file(&denied_file);
        assert_eq!(diag_denied.name, "excluded");

        let diag_empty = engine.diagnose_file(Path::new(""));
        assert!(diag_empty.error.is_some());

        // External volumes query & forget error on missing path.
        let _volumes = engine.list_external_volumes();
        assert!(engine.forget_external_volume(&other_dir).is_err());
    }

    #[test]
    fn phase4_scope_drains_content_preserves_ocr_filter_and_skips_placeholder_images() {
        let temp = make_temp_dir("phase4-scope");
        let root = temp.0.join("workspace");
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();

        let note = docs.join("quarterly-report.txt");
        fs::write(&note, "Phase 4 offline semantic needle alpha-omega\n").unwrap();

        let db_path = temp.0.join("index.sqlite");
        let engine = EngineHandle::open(&db_path).expect("open handle");
        assert_eq!(engine.gemma_coverage_counts(), (0, 0));
        assert!(!engine.is_gemma_session_warm());
        assert!(
            engine
                .try_search_semantic_cached("alpha omega", 5)
                .is_none()
        );
        assert!(engine.search_images("sunset", 5).unwrap().is_empty());
        assert!(engine.search_semantic("alpha omega", 5).unwrap().is_empty());

        let wait_ready = |rx: &std::sync::mpsc::Receiver<EngineEvent>| {
            let mut saw_ready = false;
            while let Ok(evt) = rx.recv_timeout(std::time::Duration::from_secs(10)) {
                if evt == EngineEvent::Ready {
                    saw_ready = true;
                    break;
                }
                assert_ne!(evt, EngineEvent::ReindexFailed, "scope reindex failed");
            }
            assert!(saw_ready, "expected EngineEvent::Ready");
        };

        // 1. Apply name-only scope first.
        let (tx, rx) = std::sync::mpsc::channel();
        engine
            .apply_scope_and_reindex(
                IndexScopeView {
                    roots: vec![root.to_string_lossy().into_owned()],
                    allow: Vec::new(),
                    deny: Vec::new(),
                    documents: false,
                    content_roots: Vec::new(),
                    image_ocr: false,
                    enable_images: true,
                    ..IndexScopeView::default()
                },
                move |event| {
                    let _ = tx.send(event);
                },
            )
            .unwrap();
        wait_ready(&rx);
        assert!(
            engine
                .search("alpha-omega", Mode::Text, 10)
                .unwrap()
                .is_empty()
        );

        // 2. Toggle documents + enable_images=false on the same name scope and verify
        // `apply_content_scope_with_filter` persists flags and drains `index_content`.
        let (tx2, rx2) = std::sync::mpsc::channel();
        engine
            .apply_scope_and_reindex(
                IndexScopeView {
                    roots: vec![root.to_string_lossy().into_owned()],
                    allow: Vec::new(),
                    deny: Vec::new(),
                    documents: true,
                    content_roots: vec![docs.to_string_lossy().into_owned()],
                    image_ocr: false,
                    enable_images: false,
                    ..IndexScopeView::default()
                },
                move |event| {
                    let _ = tx2.send(event);
                },
            )
            .unwrap();
        wait_ready(&rx2);

        let view = engine.current_scope_view();
        assert!(view.documents);
        assert!(!view.image_ocr);
        assert!(!view.enable_images);

        let text_hits = engine.search("alpha-omega", Mode::Text, 10).unwrap();
        assert!(
            text_hits.iter().any(|h| h.name == "quarterly-report.txt"),
            "expected drained document text hit, got {text_hits:?}"
        );

        // 3. Flip `image_ocr` and `enable_images` under same_name_scope and verify persistence.
        let (tx3, rx3) = std::sync::mpsc::channel();
        engine
            .apply_scope_and_reindex(
                IndexScopeView {
                    roots: vec![root.to_string_lossy().into_owned()],
                    allow: Vec::new(),
                    deny: Vec::new(),
                    documents: true,
                    content_roots: vec![docs.to_string_lossy().into_owned()],
                    image_ocr: true,
                    enable_images: true,
                    ..IndexScopeView::default()
                },
                move |event| {
                    let _ = tx3.send(event);
                },
            )
            .unwrap();
        wait_ready(&rx3);
        let view3 = engine.current_scope_view();
        assert!(view3.image_ocr);
        assert!(view3.enable_images);

        // 4. Verify placeholder image rows in SQLite are never queued/extracted into `document`
        // or `image_embedding` (zero-hydration guarantee).
        let placeholder_img = docs.join("cloud-only.png");
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute(
            "INSERT INTO item(path, display, kind, availability, name, full, initials, searchable_path, mtime) VALUES (?1, ?2, 'file', 'placeholder', ?3, '', '', ?4, 1)",
            rusqlite::params![
                placeholder_img.to_string_lossy().as_ref(),
                "cloud-only.png",
                "cloud-only.png",
                placeholder_img.to_string_lossy().to_lowercase(),
            ],
        )
        .unwrap();
        let placeholder_id = conn.last_insert_rowid();
        drop(conn);

        lumen::apply_content_scope_with_filter(
            &db_path,
            vec![docs.clone()],
            false,
            true,
            Some(lumen::ContentFilter::default()),
        )
        .unwrap();
        let conn_check = lumen::open_read(&db_path).unwrap();
        let queued: i64 = conn_check
            .query_row(
                "SELECT count(*) FROM content_job WHERE item_id=?1",
                [placeholder_id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(queued, 0, "placeholder image must never be queued for OCR");
        assert_eq!(engine.gemma_coverage_counts(), (0, 0));
    }

    #[test]
    fn reload_keeps_existing_session_and_gemma_state() {
        let temp = make_temp_dir("reload-keeps");
        let root = temp.0.join("workspace");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("notes.txt"), "reload preservation check\n").unwrap();

        let db_path = temp.0.join("index.sqlite");
        let engine = EngineHandle::open(&db_path).expect("open handle");
        assert_eq!(engine.session_open_count.load(Ordering::Relaxed), 0);

        engine.index_directory(&root, false).expect("index dir");
        assert_eq!(engine.session_open_count.load(Ordering::Relaxed), 1);

        // Simulate active Gemma usage timestamp and verify repeated reload() keeps both
        // the live SearchSession (NameFast SoA) and Gemma state intact.
        let now = Instant::now();
        *engine.last_gemma_used.lock().unwrap() = Some(now);
        for _ in 0..5 {
            assert!(engine.reload().unwrap());
        }
        assert_eq!(
            engine.session_open_count.load(Ordering::Relaxed),
            1,
            "reload() must not reopen SearchSession when one is already live"
        );
        assert_eq!(
            *engine.last_gemma_used.lock().unwrap(),
            Some(now),
            "reload() must never clear Gemma session/activity state"
        );

        // Explicit force_reload_session() does reopen SearchSession, still preserving Gemma state.
        assert!(engine.force_reload_session().unwrap());
        assert_eq!(engine.session_open_count.load(Ordering::Relaxed), 2);
        assert_eq!(*engine.last_gemma_used.lock().unwrap(), Some(now));

        // Explicit reset_gemma_session() clears Gemma state.
        engine.reset_gemma_session();
        assert!(engine.last_gemma_used.lock().unwrap().is_none());

        // Idle timeout > 5 min evicts Gemma timestamp cleanly.
        *engine.last_gemma_used.lock().unwrap() =
            Instant::now().checked_sub(GEMMA_IDLE_TIMEOUT + Duration::from_secs(1));
        assert!(engine.evict_idle_gemma_session());
        assert!(engine.last_gemma_used.lock().unwrap().is_none());
    }

    #[test]
    fn cached_status_avoids_reopening_sqlite_after_refresh_cached_status() {
        let temp = make_temp_dir("cached-status");
        let root = temp.0.join("workspace");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("alpha.txt"), "alpha\n").unwrap();
        fs::write(root.join("beta.txt"), "beta\n").unwrap();

        let db_path = temp.0.join("index.sqlite");
        let engine = EngineHandle::open(&db_path).expect("open handle");
        engine.index_directory(&root, false).expect("index dir");

        let refreshed = engine.refresh_cached_status();
        assert!(refreshed.ready);
        assert!(refreshed.total_items >= 2);

        // Mutate SQLite directly outside EngineHandle; cached_status() and status()
        // must serve the cached view without running SQLite COUNT(*) queries.
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        let extra = root.join("external-inserted.txt");
        conn.execute(
            "INSERT INTO item(path, display, kind, availability, name, full, initials, searchable_path, mtime)
             VALUES (?1, 'external-inserted.txt', 'file', 'local', 'external-inserted.txt', '', '', ?2, 1)",
            rusqlite::params![
                extra.to_string_lossy().as_ref(),
                extra.to_string_lossy().to_lowercase(),
            ],
        )
        .unwrap();
        drop(conn);

        assert_eq!(
            engine.cached_status().total_items,
            refreshed.total_items,
            "cached_status() must not query SQLite repeatedly"
        );
        assert_eq!(
            engine.status().total_items,
            refreshed.total_items,
            "status() must return cached_status()"
        );

        let updated = engine.refresh_cached_status();
        assert_eq!(updated.total_items, refreshed.total_items + 1);
        assert_eq!(engine.cached_status().total_items, updated.total_items);
    }

    #[test]
    fn excerpt_works_without_spawning_name_fast() {
        let temp = make_temp_dir("excerpt-no-namefast");
        let root = temp.0.join("workspace");
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let note = docs.join("brief.txt");
        fs::write(
            &note,
            "Introductory context.\n\nKey needle lumen-excerpt-token appears here.\n\nClosing notes.\n",
        )
        .unwrap();

        let db_path = temp.0.join("index.sqlite");
        let engine = EngineHandle::open(&db_path).expect("open nonexistent db handle");
        assert!(engine.session.lock().unwrap().is_none());

        // Populate database externally so engine.session remains None.
        let scope = Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![docs.clone()]),
            ..Scope::default()
        };
        lumen::scan(&db_path, &scope).expect("scan db");
        lumen::index_content(&db_path, 16).expect("index content");

        let canonical_note = canonical_db_path(&note);
        let ex = engine.excerpt(&canonical_note, Some("lumen-excerpt-token"), None, 500);
        assert!(
            ex.as_deref()
                .is_some_and(|s| s.contains("lumen-excerpt-token")),
            "expected excerpt containing query needle, got {ex:?}"
        );
        assert!(
            engine.session.lock().unwrap().is_none(),
            "excerpt() must use open_with_names(..., false) without initializing SearchSession/NameFast"
        );
        assert_eq!(engine.session_open_count.load(Ordering::Relaxed), 0);

        // Once a session is open, excerpt() continues to work seamlessly via the existing session.
        assert!(engine.reload().unwrap());
        assert_eq!(engine.session_open_count.load(Ordering::Relaxed), 1);
        let ex2 = engine.excerpt(&canonical_note, Some("lumen-excerpt-token"), None, 500);
        assert!(
            ex2.as_deref()
                .is_some_and(|s| s.contains("lumen-excerpt-token"))
        );
        assert!(
            engine
                .excerpt("", Some("lumen-excerpt-token"), None, 500)
                .is_none()
        );
    }

    #[test]
    fn background_content_drain_completes_beyond_eight_batches() {
        let temp = make_temp_dir("continuous-content-drain");
        let root = temp.0.join("workspace");
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();

        // 530 files exceeds 8 * 64 = 512 so an artificial 8-batch cap would leave pending > 0.
        for i in 0..530 {
            let file = docs.join(format!("doc_{i:03}.txt"));
            fs::write(
                &file,
                format!("Document body token_{i:03} omega-drain-marker\n"),
            )
            .unwrap();
        }

        let db_path = temp.0.join("index.sqlite");
        let engine = EngineHandle::open(&db_path).expect("open handle");
        let (tx, rx) = std::sync::mpsc::channel();
        engine
            .apply_scope_and_reindex(
                IndexScopeView {
                    roots: vec![root.to_string_lossy().into_owned()],
                    allow: Vec::new(),
                    deny: Vec::new(),
                    documents: true,
                    content_roots: vec![docs.to_string_lossy().into_owned()],
                    image_ocr: false,
                    enable_images: false,
                    ..IndexScopeView::default()
                },
                move |event| {
                    let _ = tx.send(event);
                },
            )
            .unwrap();

        let mut saw_ready = false;
        while let Ok(evt) = rx.recv_timeout(Duration::from_secs(15)) {
            if evt == EngineEvent::Ready {
                saw_ready = true;
                break;
            }
            assert_ne!(evt, EngineEvent::ReindexFailed);
        }
        assert!(saw_ready, "expected EngineEvent::Ready");

        // Wait for the background content drain worker to finish naturally (without cancelling it).
        let drain_thread = engine.content_drain.thread.lock().unwrap().take();
        if let Some(join) = drain_thread {
            join.join().expect("content drain thread panicked");
        }
        let conn = lumen::open_read(&db_path).unwrap();
        let pending: i64 = conn
            .query_row("SELECT count(*) - count(stamp) FROM content_job", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(
            pending, 0,
            "continuous background ContentBatch::stream must drain all 530 docs without 8-batch cap"
        );
    }

    #[test]
    fn slow_lane_does_not_contend_with_session_and_pdf_matched_page_resolves() {
        let temp = make_temp_dir("slow-lane-pdf-page");
        let root = temp.0.join("workspace");
        fs::create_dir_all(&root).unwrap();
        let txt = root.join("readme.txt");
        fs::write(&txt, "unique-slow-lane-needle inside text\n").unwrap();
        let pdf = root.join("manual.pdf");
        fs::write(&pdf, b"%PDF-1.4\n").unwrap();

        let db_path = temp.0.join("index.sqlite");
        let scope = Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![root.clone()]),
            ..Scope::default()
        };
        lumen::scan(&db_path, &scope).unwrap();
        lumen::index_content(&db_path, 16).unwrap();

        // Populate pdf_page + document rows for `manual.pdf` directly so pdf_matched_page
        // can be verified across multi-page spans without needing an external PDF extractor.
        let pdf_path_str = canonical_db_path(&pdf);
        {
            let conn = rusqlite::Connection::open(&db_path).unwrap();
            let item_id: i64 = conn
                .query_row(
                    "SELECT id FROM item WHERE path = ?1",
                    [&pdf_path_str],
                    |r| r.get(0),
                )
                .unwrap();
            let body = "Page one intro text.\nPage two contains quarterly budget forecast.\nPage three appendix.";
            let p1_end = "Page one intro text.\n".len();
            let p2_end = p1_end + "Page two contains quarterly budget forecast.\n".len();
            conn.execute(
                "INSERT OR REPLACE INTO document(id, body, normalized) VALUES (?1, ?2, ?3)",
                rusqlite::params![item_id, body, body.to_lowercase()],
            )
            .unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO pdf_page(document_id, page, start_byte, end_byte) VALUES (?1, 1, 0, ?2)",
                rusqlite::params![item_id, p1_end as i64],
            )
            .unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO pdf_page(document_id, page, start_byte, end_byte) VALUES (?1, 2, ?2, ?3)",
                rusqlite::params![item_id, p1_end as i64, p2_end as i64],
            )
            .unwrap();
            conn.execute(
                "INSERT OR REPLACE INTO pdf_page(document_id, page, start_byte, end_byte) VALUES (?1, 3, ?2, ?3)",
                rusqlite::params![item_id, p2_end as i64, body.len() as i64],
            )
            .unwrap();
        }

        let engine = EngineHandle::open(&db_path).unwrap();
        // Hold `self.session` mutex while running `search_lane_slow` to prove zero lock contention!
        let _held = engine.session.lock().unwrap();
        let slow_hits = engine
            .search_lane_slow("unique-slow-lane-needle", Mode::Text, 10)
            .expect("slow lane search succeeds while primary session lock is held");
        assert_eq!(slow_hits.len(), 1);
        assert!(slow_hits[0].name == "readme.txt");

        let latest_gen = Arc::new(AtomicU64::new(7));
        let stale_slow = engine
            .search_lane_slow_cancellable("unique-slow-lane-needle", Mode::Text, 10, 6, &latest_gen)
            .expect("stale cancellable slow search returns Ok(empty)");
        assert!(stale_slow.is_empty());
        let fresh_slow = engine
            .search_lane_slow_cancellable("unique-slow-lane-needle", Mode::Text, 10, 7, &latest_gen)
            .expect("current-generation cancellable slow search succeeds");
        assert_eq!(fresh_slow.len(), 1);
        assert_eq!(fresh_slow[0].name, "readme.txt");

        assert_eq!(
            engine.pdf_matched_page(&pdf_path_str, Some("quarterly budget")),
            Some(2)
        );
        assert_eq!(
            engine.pdf_matched_page(&pdf_path_str, Some("appendix")),
            Some(3)
        );
        assert_eq!(
            engine.pdf_matched_page(&pdf_path_str, Some("missing")),
            None
        );
        assert_eq!(engine.pdf_matched_page(&pdf_path_str, None), None);
    }

    #[test]
    fn local_openai_probe_index_coverage_and_cached_search_roundtrip() {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback mock server");
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop_server = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_server);

        let server = std::thread::spawn(move || {
            let vector_for = |text: &str| -> Vec<f32> {
                let mut vec = vec![0.0_f32; 16];
                let lower = text.to_ascii_lowercase();
                if lower.contains("solar") || lower.contains("photovoltaic") {
                    vec[0] = 1.0;
                } else {
                    vec[1] = 1.0;
                }
                vec
            };

            while !stop_clone.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut buf = vec![0u8; 64 * 1024];
                        let mut n = 0usize;
                        loop {
                            match stream.read(&mut buf[n..]) {
                                Ok(0) => break,
                                Ok(read) => {
                                    n += read;
                                    if let Some(hdr_end) =
                                        buf[..n].windows(4).position(|w| w == b"\r\n\r\n")
                                    {
                                        let headers = String::from_utf8_lossy(&buf[..hdr_end]);
                                        let content_len = headers
                                            .lines()
                                            .find_map(|line| {
                                                let (k, v) = line.split_once(':')?;
                                                k.trim()
                                                    .eq_ignore_ascii_case("content-length")
                                                    .then(|| v.trim().parse::<usize>().ok())
                                                    .flatten()
                                            })
                                            .unwrap_or(0);
                                        if n >= hdr_end + 4 + content_len {
                                            break;
                                        }
                                    }
                                }
                                Err(err)
                                    if err.kind() == std::io::ErrorKind::WouldBlock
                                        || err.kind() == std::io::ErrorKind::TimedOut =>
                                {
                                    break;
                                }
                                Err(_) => break,
                            }
                        }
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let Some((_, body)) = req.split_once("\r\n\r\n") else {
                            continue;
                        };
                        let parsed: serde_json::Value =
                            serde_json::from_str(body).unwrap_or_default();
                        let inputs: Vec<String> = parsed["input"]
                            .as_array()
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|v| v.as_str().map(str::to_string))
                                    .collect()
                            })
                            .unwrap_or_default();
                        let data: Vec<serde_json::Value> = inputs
                            .iter()
                            .enumerate()
                            .map(|(i, text)| {
                                serde_json::json!({
                                    "index": i,
                                    "embedding": vector_for(text),
                                })
                            })
                            .collect();
                        let payload =
                            serde_json::to_string(&serde_json::json!({ "data": data })).unwrap();
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            payload.len(),
                            payload
                        );
                        let _ = stream.write_all(response.as_bytes());
                        let _ = stream.flush();
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let url = format!("http://127.0.0.1:{port}/v1");
        let model = "nomic-embed-text";

        // Rejects empty model and non-loopback / https endpoints strictly.
        assert!(test_local_openai_embedding(&url, "   ").is_err());
        assert!(test_local_openai_embedding("https://api.openai.com/v1", model).is_err());
        assert!(test_local_openai_embedding("http://192.168.1.25:11434/v1", model).is_err());
        assert_eq!(test_local_openai_embedding(&url, model).unwrap(), 16);

        let temp = make_temp_dir("local-openai-engine");
        let docs = temp.0.join("docs");
        fs::create_dir_all(&docs).unwrap();
        fs::write(
            docs.join("solar-guide.txt"),
            "Solar photovoltaic panel installation tilt angle guide for winter sun.\n",
        )
        .unwrap();
        fs::write(
            docs.join("recipe.txt"),
            "Sourdough starter hydration ratio and oven baking schedule.\n",
        )
        .unwrap();

        let db_path = temp.0.join("index.sqlite");
        let engine = EngineHandle::open(&db_path).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        engine
            .apply_scope_and_reindex(
                IndexScopeView {
                    roots: vec![docs.to_string_lossy().into_owned()],
                    allow: Vec::new(),
                    deny: Vec::new(),
                    documents: true,
                    content_roots: vec![docs.to_string_lossy().into_owned()],
                    image_ocr: false,
                    enable_images: false,
                    ..IndexScopeView::default()
                },
                move |evt| {
                    let _ = tx.send(evt);
                },
            )
            .unwrap();
        while let Ok(evt) = rx.recv_timeout(Duration::from_secs(10)) {
            if evt == EngineEvent::Ready {
                break;
            }
            assert_ne!(evt, EngineEvent::ReindexFailed);
        }

        assert_eq!(engine.local_openai_coverage_count(&url, model), 0);
        assert!(
            engine
                .try_search_semantic_cached_with_config(
                    "solar panel",
                    5,
                    "local_openai",
                    &url,
                    model
                )
                .is_none()
        );
        assert!(
            engine
                .search_semantic_with_config(
                    "solar panel",
                    5,
                    "local_openai",
                    "https://evil.example/v1",
                    model
                )
                .is_err()
        );

        let (indexed, images) = engine
            .run_embedding_index_now("local_openai", &url, model)
            .expect("index local openai embeddings");
        assert_eq!(indexed, 2);
        assert_eq!(images, 0);
        assert_eq!(engine.local_openai_coverage_count(&url, model), 2);
        assert_eq!(
            engine.local_openai_coverage_count("https://evil.example/v1", model),
            0
        );

        let hits = engine
            .search_semantic_with_config("solar panel", 5, "local_openai", &url, model)
            .expect("semantic search via local openai");
        assert_eq!(
            hits.first().map(|h| h.name.as_str()),
            Some("solar-guide.txt")
        );

        // Warm cache returns hits on keystroke fast-path for matching config, and misses on config mismatch.
        let cached = engine
            .try_search_semantic_cached_with_config("solar panel", 5, "local_openai", &url, model)
            .expect("warm local openai cache hit");
        assert_eq!(
            cached.first().map(|h| h.name.as_str()),
            Some("solar-guide.txt")
        );
        assert!(
            engine
                .try_search_semantic_cached_with_config(
                    "solar panel",
                    5,
                    "local_openai",
                    &url,
                    "different-model"
                )
                .is_none()
        );

        // set_embedding_config switches status/coverage reporting to active local_openai model.
        engine.set_embedding_config(EmbeddingRuntimeConfig {
            enabled: true,
            backend: "local_openai".to_string(),
            local_openai_url: url.clone(),
            local_openai_model: model.to_string(),
            allow_lan_http: false,
        });
        assert_eq!(engine.gemma_coverage_counts().0, 2);
        let status = engine.refresh_cached_status();
        assert!(status.ready);
        assert!(status.documents >= 2);
        let semantic = status.semantic_coverage.expect("semantic_coverage");
        assert!(semantic.documents_enabled);
        assert_eq!(semantic.embedded_chunks, 2);
        assert!(semantic.backend_label.contains("nomic-embed-text"));
        assert!(status.content_coverage.is_some());
        assert!(status.image_coverage.is_some());

        stop_server.store(true, Ordering::Release);
        let _ = server.join();
    }

    #[test]
    fn rc4_content_filter_preview_pause_and_pipeline_work() {
        let temp = make_temp_dir("rc4-filter-preview");
        let root = temp.0.join("workspace");
        let docs = root.join("docs");
        let nm = docs.join("node_modules");
        fs::create_dir_all(&nm).unwrap();
        fs::write(docs.join("notes.txt"), "hello world").unwrap();
        fs::write(docs.join("main.rs"), "fn main() {}").unwrap();
        fs::write(nm.join("noise.js"), "console.log(1)").unwrap();

        let db_path = temp.0.join("index.sqlite");
        let engine = EngineHandle::open(&db_path).unwrap();

        let (tx, rx) = std::sync::mpsc::channel();
        let scope_view = IndexScopeView {
            roots: vec![root.to_string_lossy().into_owned()],
            allow: Vec::new(),
            deny: Vec::new(),
            documents: true,
            content_roots: vec![docs.to_string_lossy().into_owned()],
            image_ocr: false,
            enable_images: true,
            enable_code: true,
            enable_pdf: false,
            enable_docx: true,
            enable_text: true,
            allow_extensions: vec!["rs".to_string(), "txt".to_string()],
            deny_extensions: vec!["tmp".to_string()],
            deny_folders: vec!["secret_cache".to_string()],
            ..IndexScopeView::default()
        };
        engine
            .apply_scope_and_reindex(scope_view.clone(), move |evt| {
                let _ = tx.send(evt);
            })
            .unwrap();
        while let Ok(evt) = rx.recv_timeout(Duration::from_secs(10)) {
            if evt == EngineEvent::Ready {
                break;
            }
            assert_ne!(evt, EngineEvent::ReindexFailed);
        }

        let persisted = engine.current_scope_view();
        assert!(persisted.enable_code);
        assert!(!persisted.enable_pdf);
        assert!(persisted.enable_docx);
        assert!(persisted.enable_text);
        assert!(persisted.enable_images);
        assert_eq!(persisted.allow_extensions, vec!["rs", "txt"]);
        assert_eq!(persisted.deny_extensions, vec!["tmp"]);
        assert_eq!(persisted.deny_folders, vec!["secret_cache"]);

        let preview = engine
            .preview_content_scope(&scope_view)
            .expect("preview content scope");
        assert!(preview.total_files >= 2);
        assert!(preview.text >= 1);
        assert!(preview.code >= 1);

        let st_before = engine.refresh_cached_status();
        assert!(st_before.scan_progress.is_some());
        assert!(!st_before.indexing_paused);

        engine.set_indexing_paused(true);
        let st_paused = engine.status();
        assert!(st_paused.indexing_paused);
        assert_eq!(st_paused.watcher_state, "paused");

        engine.set_indexing_paused(false);
        assert!(!engine.status().indexing_paused);
        engine.restart_watcher();
        assert!(!engine.status().indexing_paused);
    }

    #[test]
    fn scope_normalization_promotes_secondary_roots_and_indexes_dev_source_files() {
        let temp = make_temp_dir("rc5-secondary-root");
        let default_home = temp.0.join("c_users_alice");
        let secondary_drive = temp.0.join("d_drive");
        let rope_source = secondary_drive
            .join("dev")
            .join("python")
            .join("Rope-Sapphire")
            .join("source");
        fs::create_dir_all(&default_home).unwrap();
        fs::create_dir_all(&rope_source).unwrap();
        fs::write(default_home.join("readme.txt"), "home doc\n").unwrap();
        let target_py = rope_source.join("sapphire_core.py");
        fs::write(&target_py, "def sapphire_entry():\n    return 42\n").unwrap();

        let (roots_a, allow_a) = normalize_scope_roots_and_allow(
            vec![default_home.clone()],
            vec![rope_source.clone()],
            &[],
            std::slice::from_ref(&default_home),
            |_| false,
        );
        assert!(path_is_covered_by(&roots_a, &rope_source));
        assert_eq!(allow_a, vec![rope_source.clone()]);

        let (roots_b, allow_b) = normalize_scope_roots_and_allow(
            vec![default_home.clone()],
            vec![default_home.clone()],
            std::slice::from_ref(&rope_source),
            std::slice::from_ref(&default_home),
            |_| false,
        );
        assert!(path_is_covered_by(&roots_b, &rope_source));
        assert!(path_is_covered_by(&allow_b, &rope_source));

        let db_path = temp.0.join("index.sqlite");
        let engine = EngineHandle::open(&db_path).expect("open engine");
        let (tx, rx) = std::sync::mpsc::channel();
        // Simulate a user adding a path on D:\ to content_roots while roots still only holds C:\Users\...
        engine
            .apply_scope_and_reindex(
                IndexScopeView {
                    roots: vec![default_home.to_string_lossy().into_owned()],
                    allow: Vec::new(),
                    deny: Vec::new(),
                    documents: true,
                    content_roots: vec![rope_source.to_string_lossy().into_owned()],
                    enable_code: true,
                    ..IndexScopeView::default()
                },
                move |evt| {
                    let _ = tx.send(evt);
                },
            )
            .expect("apply scope");

        let mut saw_preparing = false;
        let mut saw_ready = false;
        while let Ok(evt) = rx.recv_timeout(Duration::from_secs(10)) {
            if engine.cached_status().indexing {
                saw_preparing = true;
            }
            if evt == EngineEvent::Ready {
                saw_ready = true;
                break;
            }
            assert_ne!(evt, EngineEvent::ReindexFailed);
        }
        assert!(saw_preparing || engine.cached_status().ready);
        assert!(saw_ready);

        let hits = engine
            .search("sapphire_core.py", Mode::Name, 10)
            .expect("search secondary root file");
        assert!(
            hits.iter().any(|h| h.name == "sapphire_core.py"),
            "expected sapphire_core.py from secondary D:\\-style root to be searchable, got {hits:?}"
        );
        let scope_after = engine.cached_scope_view();
        assert!(scope_after.roots.len() >= 2);
    }

    #[test]
    fn battery_and_low_power_policies_scale_timeouts_and_throttle_background_status() {
        assert_eq!(
            adaptive_gemma_idle_timeout_for(lumen::MemoryTier::High, false, false),
            GEMMA_IDLE_TIMEOUT
        );
        assert_eq!(
            adaptive_gemma_idle_timeout_for(lumen::MemoryTier::Low, false, false),
            LOW_RAM_GEMMA_IDLE_TIMEOUT
        );
        assert_eq!(
            adaptive_gemma_idle_timeout_for(lumen::MemoryTier::High, true, false),
            BATTERY_GEMMA_IDLE_TIMEOUT
        );
        assert_eq!(
            adaptive_gemma_idle_timeout_for(lumen::MemoryTier::High, false, true),
            LOW_POWER_GEMMA_IDLE_TIMEOUT
        );

        assert_eq!(
            watch_content_drain_cooldown(false, false),
            Duration::from_secs(10)
        );
        assert_eq!(
            watch_content_drain_cooldown(true, false),
            Duration::from_secs(30)
        );
        assert_eq!(
            watch_content_drain_cooldown(true, true),
            Duration::from_secs(60)
        );

        assert_eq!(
            background_status_refresh_interval(true, true, true),
            Some(Duration::from_secs(2))
        );
        assert_eq!(
            background_status_refresh_interval(false, false, false),
            Some(Duration::from_secs(15))
        );
        assert_eq!(
            background_status_refresh_interval(false, true, false),
            Some(Duration::from_secs(45))
        );
        assert_eq!(background_status_refresh_interval(false, false, true), None);

        let temp = make_temp_dir("lumen-win-status-throttle");
        let root = temp.0.join("docs");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("note.txt"), "battery test").unwrap();
        let db_path = temp.0.join("index.sqlite");
        let engine = EngineHandle::open(&db_path).expect("open engine");
        engine.index_directory(&root, false).expect("index dir");
        engine.set_settings_visible(false);
        // Right after index_directory refreshed status, an immediate non-forced watch refresh is throttled.
        assert!(engine.maybe_refresh_cached_status(true));
        assert!(!engine.maybe_refresh_cached_status(false));
    }

    #[test]
    fn last_save_during_status_throttle_and_cooldown_converges_content_and_semantic() {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback mock server");
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop_server = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_server);

        let server = std::thread::spawn(move || {
            let vector_for = |text: &str| -> Vec<f32> {
                let mut vec = vec![0.0_f32; 16];
                let lower = text.to_ascii_lowercase();
                if lower.contains("quantum") || lower.contains("entanglement") {
                    vec[0] = 1.0;
                } else if lower.contains("solar") || lower.contains("photovoltaic") {
                    vec[1] = 1.0;
                } else {
                    vec[2] = 1.0;
                }
                vec
            };

            while !stop_clone.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut buf = vec![0u8; 64 * 1024];
                        let mut n = 0usize;
                        loop {
                            match stream.read(&mut buf[n..]) {
                                Ok(0) => break,
                                Ok(read) => {
                                    n += read;
                                    if let Some(hdr_end) =
                                        buf[..n].windows(4).position(|w| w == b"\r\n\r\n")
                                    {
                                        let headers = String::from_utf8_lossy(&buf[..hdr_end]);
                                        let content_len = headers
                                            .lines()
                                            .find_map(|line| {
                                                let (k, v) = line.split_once(':')?;
                                                k.trim()
                                                    .eq_ignore_ascii_case("content-length")
                                                    .then(|| v.trim().parse::<usize>().ok())
                                                    .flatten()
                                            })
                                            .unwrap_or(0);
                                        if n >= hdr_end + 4 + content_len {
                                            break;
                                        }
                                    }
                                }
                                Err(err)
                                    if err.kind() == std::io::ErrorKind::WouldBlock
                                        || err.kind() == std::io::ErrorKind::TimedOut =>
                                {
                                    break;
                                }
                                Err(_) => break,
                            }
                        }
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let Some((_, body)) = req.split_once("\r\n\r\n") else {
                            continue;
                        };
                        let parsed: serde_json::Value =
                            serde_json::from_str(body).unwrap_or_default();
                        let inputs: Vec<String> = parsed["input"]
                            .as_array()
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|v| v.as_str().map(str::to_string))
                                    .collect()
                            })
                            .unwrap_or_default();
                        let data: Vec<serde_json::Value> = inputs
                            .iter()
                            .enumerate()
                            .map(|(i, text)| {
                                serde_json::json!({
                                    "index": i,
                                    "embedding": vector_for(text),
                                })
                            })
                            .collect();
                        let payload =
                            serde_json::to_string(&serde_json::json!({ "data": data })).unwrap();
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            payload.len(),
                            payload
                        );
                        let _ = stream.write_all(response.as_bytes());
                        let _ = stream.flush();
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let url = format!("http://127.0.0.1:{port}/v1");
        let model = "nomic-embed-text";

        let temp = make_temp_dir("last-save-trailing-drain");
        let docs = temp.0.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let note = docs.join("briefing.txt");
        let filler = docs.join("control.txt");
        fs::write(&filler, "Unrelated neutral baking log.\n").unwrap();

        let write_version = |path: &Path, body: &str, secs: u64| {
            let mut f = fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(path)
                .unwrap();
            f.write_all(body.as_bytes()).unwrap();
            f.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(secs))
                .unwrap();
        };

        // Initial seed before v1/v2 rapid edits.
        write_version(&note, "initial baseline draft\n", 1_700_000_000);
        let db_path = temp.0.join("index.sqlite");
        let scope = Scope {
            roots: vec![docs.clone()],
            documents: true,
            content_roots: Some(vec![docs.clone()]),
            ..Scope::default()
        };
        lumen::scan(&db_path, &scope).unwrap();

        let engine = EngineHandle::open(&db_path).unwrap();
        *engine.drain_cooldown_override.lock().unwrap() = Some(Duration::from_millis(250));
        *engine.low_power_override.lock().unwrap() = Some(false);
        *engine.on_battery_override.lock().unwrap() = Some(false);
        engine.set_settings_visible(false);
        let notifier: Arc<dyn Fn(EngineEvent) + Send + Sync> = Arc::new(|_| {});
        engine.record_notifier(&notifier);
        engine.set_embedding_config(EmbeddingRuntimeConfig {
            enabled: true,
            backend: "local_openai".to_string(),
            local_openai_url: url.clone(),
            local_openai_model: model.to_string(),
            allow_lan_http: false,
        });

        // Wait until baseline seed is indexed & idle.
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if engine
                .search("initial baseline draft", Mode::Text, 5)
                .unwrap()
                .iter()
                .any(|h| h.name == "briefing.txt")
                && engine.local_openai_coverage_count(&url, model) >= 2
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        // Save v1 while Settings is CLOSED (status refresh is now throttled for 15s!).
        write_version(
            &note,
            "v1 solar photovoltaic collector specification\n",
            1_700_000_100,
        );
        lumen::scan(&db_path, &scope).unwrap();
        engine.handle_watch_updated(&notifier);

        // Immediately save v2 within BOTH the 15s status refresh window AND the drain cooldown,
        // then sit completely idle with no Settings open and no further file events!
        std::thread::sleep(Duration::from_millis(40));
        write_version(
            &note,
            "v2 quantum entanglement resonator blueprint\n",
            1_700_000_200,
        );
        lumen::scan(&db_path, &scope).unwrap();
        engine.handle_watch_updated(&notifier);

        // Filename search must stay responsive immediately.
        let name_hits = engine.search("briefing.txt", Mode::Name, 5).unwrap();
        assert!(
            name_hits.iter().any(|h| h.name == "briefing.txt"),
            "filename search must remain available"
        );

        // Sit idle without opening Settings or generating new file events:
        // trailing catch-up must converge BOTH FTS content AND semantic embeddings to v2!
        let converge_deadline = Instant::now() + Duration::from_secs(4);
        let mut content_ok = false;
        let mut semantic_ok = false;
        while Instant::now() < converge_deadline {
            let text_v2 = engine
                .search("quantum entanglement resonator", Mode::Text, 5)
                .unwrap();
            let text_v1 = engine
                .search("solar photovoltaic collector", Mode::Text, 5)
                .unwrap();
            content_ok = text_v2.iter().any(|h| h.name == "briefing.txt") && text_v1.is_empty();
            if content_ok {
                let sem_v2 = engine
                    .search_semantic_with_config(
                        "quantum entanglement",
                        5,
                        "local_openai",
                        &url,
                        model,
                    )
                    .unwrap_or_default();
                semantic_ok = sem_v2.first().is_some_and(|h| h.name == "briefing.txt");
                if semantic_ok {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(30));
        }

        // Verify the drain worker cleanly returns to 0 active threads once drained (0Hz idle).
        let idle_deadline = Instant::now() + Duration::from_secs(2);
        let mut returned_idle = false;
        while Instant::now() < idle_deadline {
            if !engine.content_drain.state.lock().unwrap().active {
                returned_idle = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }

        stop_server.store(true, Ordering::Release);
        let _ = server.join();
        engine.stop_content_drain();

        assert!(
            content_ok,
            "content FTS index failed to converge to last saved version v2 while sitting idle"
        );
        assert!(
            semantic_ok,
            "semantic index failed to converge to last saved version v2 while sitting idle"
        );
        assert!(
            returned_idle,
            "content drain worker must exit back to 0 active threads after converging"
        );
    }

    #[test]
    fn stop_content_drain_wakes_cooldown_parked_worker_immediately() {
        let temp = make_temp_dir("stop-wakes-cooldown");
        let docs = temp.0.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let note = docs.join("draft.txt");
        fs::write(&note, "version one draft\n").unwrap();

        let db_path = temp.0.join("index.sqlite");
        let scope = Scope {
            roots: vec![docs.clone()],
            documents: true,
            content_roots: Some(vec![docs.clone()]),
            ..Scope::default()
        };
        lumen::scan(&db_path, &scope).unwrap();

        let engine = EngineHandle::open(&db_path).unwrap();
        *engine.drain_cooldown_override.lock().unwrap() = Some(Duration::from_secs(60));
        let notifier: Arc<dyn Fn(EngineEvent) + Send + Sync> = Arc::new(|_| {});

        // Run first pass immediately (sets last_started = now).
        engine.maybe_start_background_index_pipeline(Some(Arc::clone(&notifier)), false);
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if !engine.content_drain.state.lock().unwrap().active {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }

        // Write a second version inside the 60s cooldown so the worker parks on Condvar.
        let mut f = fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&note)
            .unwrap();
        std::io::Write::write_all(&mut f, b"version two parked\n").unwrap();
        f.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_500))
            .unwrap();
        lumen::scan(&db_path, &scope).unwrap();
        engine.handle_watch_updated(&notifier);
        assert!(
            engine.content_drain.state.lock().unwrap().active,
            "worker should be parked waiting for the trailing cooldown pass"
        );

        let started_stop = Instant::now();
        engine.stop_content_drain();
        assert!(
            started_stop.elapsed() < Duration::from_secs(2),
            "stop_content_drain must wake cooldown-parked worker immediately, took {:?}",
            started_stop.elapsed()
        );
        assert!(!engine.content_drain.state.lock().unwrap().active);
    }

    #[test]
    fn non_document_watch_update_does_not_spawn_content_drain() {
        let temp = make_temp_dir("non-doc-no-drain");
        let root = temp.0.join("workspace");
        let docs = root.join("docs");
        let misc = root.join("misc");
        fs::create_dir_all(&docs).unwrap();
        fs::create_dir_all(&misc).unwrap();
        fs::write(docs.join("readme.txt"), "indexed content\n").unwrap();

        let db_path = temp.0.join("index.sqlite");
        let scope = Scope {
            roots: vec![root.clone()],
            documents: true,
            content_roots: Some(vec![docs.clone()]),
            ..Scope::default()
        };
        lumen::scan(&db_path, &scope).unwrap();
        let stop = AtomicBool::new(false);
        lumen::ContentBatch::stream(&db_path, 64, &stop, |_| Ok(())).unwrap();

        let engine = EngineHandle::open(&db_path).unwrap();
        let notifier: Arc<dyn Fn(EngineEvent) + Send + Sync> = Arc::new(|_| {});

        // Mutate a file OUTSIDE content_roots; watch updates filename table only.
        fs::write(misc.join("cache.bin"), b"0123456789").unwrap();
        lumen::scan(&db_path, &scope).unwrap();
        engine.handle_watch_updated(&notifier);

        assert!(
            !engine.content_drain.state.lock().unwrap().active,
            "non-document file churn must not spawn a background content drain thread"
        );
        assert!(
            engine.content_drain.thread.lock().unwrap().is_none(),
            "no drain thread handle should be created when nothing is pending"
        );
    }

    struct GatedLocalOpenAiServer {
        url: String,
        entered_rx: std::sync::mpsc::Receiver<()>,
        release_tx: std::sync::mpsc::Sender<()>,
        saw_v2_embed: Arc<AtomicBool>,
        stop_server: Arc<AtomicBool>,
        handle: JoinHandle<()>,
    }

    /// Spawns a deterministic loopback Local OpenAI embeddings server that responds immediately
    /// to `probe()` (`["lumen"]`), blocks on the first real passage batch until `release_tx`
    /// fires, and records whether any trailing v2 text was sent for embedding.
    fn spawn_gated_local_openai_server() -> GatedLocalOpenAiServer {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback mock server");
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let saw_v2_embed = Arc::new(AtomicBool::new(false));
        let saw_v2_embed_bg = Arc::clone(&saw_v2_embed);
        let stop_server = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop_server);

        let server = std::thread::spawn(move || {
            let mut gated_once = false;
            while !stop_bg.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut buf = vec![0u8; 256 * 1024];
                        let mut n = 0usize;
                        loop {
                            match stream.read(&mut buf[n..]) {
                                Ok(0) => break,
                                Ok(read) => {
                                    n += read;
                                    if let Some(hdr_end) =
                                        buf[..n].windows(4).position(|w| w == b"\r\n\r\n")
                                    {
                                        let headers = String::from_utf8_lossy(&buf[..hdr_end]);
                                        let content_len = headers
                                            .lines()
                                            .find_map(|line| {
                                                let (k, v) = line.split_once(':')?;
                                                k.trim()
                                                    .eq_ignore_ascii_case("content-length")
                                                    .then(|| v.trim().parse::<usize>().ok())
                                                    .flatten()
                                            })
                                            .unwrap_or(0);
                                        if n >= hdr_end + 4 + content_len {
                                            break;
                                        }
                                    }
                                }
                                Err(err)
                                    if err.kind() == std::io::ErrorKind::WouldBlock
                                        || err.kind() == std::io::ErrorKind::TimedOut =>
                                {
                                    break;
                                }
                                Err(_) => break,
                            }
                        }
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let Some((_, body)) = req.split_once("\r\n\r\n") else {
                            continue;
                        };
                        let parsed: serde_json::Value =
                            serde_json::from_str(body).unwrap_or_default();
                        let inputs: Vec<String> = parsed["input"]
                            .as_array()
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|v| v.as_str().map(str::to_string))
                                    .collect()
                            })
                            .unwrap_or_default();
                        let is_passage_batch = inputs.iter().any(|s| s != "lumen");
                        if inputs.iter().any(|s| {
                            s.contains("fts convergence beacon")
                                || s.contains("low power fts beacon")
                        }) {
                            saw_v2_embed_bg.store(true, Ordering::Release);
                        }
                        if is_passage_batch && !gated_once {
                            // Gate the first real passage batch (never `probe()` with ["lumen"]).
                            gated_once = true;
                            let _ = entered_tx.send(());
                            let _ = release_rx.recv_timeout(Duration::from_secs(10));
                        }
                        let data: Vec<serde_json::Value> = inputs
                            .iter()
                            .enumerate()
                            .map(|(i, _)| {
                                serde_json::json!({
                                    "index": i,
                                    "embedding": [1.0_f32, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
                                })
                            })
                            .collect();
                        let payload =
                            serde_json::to_string(&serde_json::json!({ "data": data })).unwrap();
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            payload.len(),
                            payload
                        );
                        let _ = stream.write_all(response.as_bytes());
                        let _ = stream.flush();
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        GatedLocalOpenAiServer {
            url: format!("http://127.0.0.1:{port}/v1"),
            entered_rx,
            release_tx,
            saw_v2_embed,
            stop_server,
            handle: server,
        }
    }

    #[test]
    fn low_power_transition_during_semantic_stage_preempts_embed_and_converges_pending_content() {
        use std::io::Write as _;

        let GatedLocalOpenAiServer {
            url,
            entered_rx,
            release_tx,
            saw_v2_embed,
            stop_server,
            handle: server,
        } = spawn_gated_local_openai_server();
        let model = "nomic-embed-text";

        let temp = make_temp_dir("low-power-preserve-content");
        let docs = temp.0.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let briefing = docs.join("briefing.txt");
        let write_version = |path: &Path, body: &str, secs: u64| {
            let mut f = fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(path)
                .unwrap();
            f.write_all(body.as_bytes()).unwrap();
            f.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(secs))
                .unwrap();
        };
        write_version(
            &briefing,
            "v1 initial baseline draft before battery saver\n",
            1_700_000_000,
        );
        // Seed 70 extra documents so semantic embedding spans multiple batches (> 64 chunks).
        for i in 0..70 {
            write_version(
                &docs.join(format!("doc_{i:02}.txt")),
                &format!("background corpus paragraph number {i} for batching\n"),
                1_700_000_000,
            );
        }

        let db_path = temp.0.join("index.sqlite");
        let scope = Scope {
            roots: vec![docs.clone()],
            documents: true,
            content_roots: Some(vec![docs.clone()]),
            ..Scope::default()
        };
        lumen::scan(&db_path, &scope).unwrap();
        // Pre-extract the 71 seed docs so Pass 1 enters `run_local_openai_embed_stage` immediately.
        lumen::ContentBatch::stream(&db_path, 128, &AtomicBool::new(false), |_| Ok(())).unwrap();

        let engine = EngineHandle::open(&db_path).unwrap();
        *engine.drain_cooldown_override.lock().unwrap() = Some(Duration::from_millis(50));
        *engine.low_power_override.lock().unwrap() = Some(false);
        *engine.on_battery_override.lock().unwrap() = Some(false);
        engine.set_settings_visible(false);
        let notifier: Arc<dyn Fn(EngineEvent) + Send + Sync> = Arc::new(|_| {});
        engine.record_notifier(&notifier);
        engine.set_embedding_config(EmbeddingRuntimeConfig {
            enabled: true,
            backend: "local_openai".to_string(),
            local_openai_url: url.clone(),
            local_openai_model: model.to_string(),
            allow_lan_http: false,
        });

        // Wait deterministically until the drain worker is inside `run_local_openai_embed_stage`.
        entered_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("worker must enter Local OpenAI embedding batch");
        assert!(
            engine.state.lock().unwrap().semantic_running,
            "semantic_running must be true while embedding batch is in flight"
        );

        // While semantic embedding is active, save v2 of briefing.txt so `content_job` has
        // a pending row and `handle_watch_updated` coalesces `st.pending = true`.
        write_version(
            &briefing,
            "v2 battery saver fts convergence beacon\n",
            1_700_000_200,
        );
        lumen::scan(&db_path, &scope).unwrap();
        engine.handle_watch_updated(&notifier);
        assert!(
            engine.content_drain.state.lock().unwrap().pending,
            "trailing watch update must mark st.pending = true on active drain worker"
        );

        // Transition into Battery Saver / Low Power Mode while semantic_running is active!
        // `handle_power_status_changed` must preempt only heavy embedding (returning immediately
        // without blocking or clearing `st.pending`).
        *engine.low_power_override.lock().unwrap() = Some(true);
        let power_started = Instant::now();
        engine.handle_power_status_changed();
        assert!(
            power_started.elapsed() < Duration::from_secs(1),
            "handle_power_status_changed must not block waiting on in-flight embed batch"
        );
        assert!(
            engine.content_drain.state.lock().unwrap().pending,
            "entering low_power_mode must preserve pending content drain instead of dropping it"
        );

        // Release the in-flight embedding HTTP request and verify convergence.
        let _ = release_tx.send(());

        let deadline = Instant::now() + Duration::from_secs(10);
        let mut content_converged = false;
        let mut returned_idle = false;
        while Instant::now() < deadline {
            let v2_hits = engine
                .search("battery saver fts convergence beacon", Mode::Text, 5)
                .unwrap();
            let v1_hits = engine
                .search("initial baseline draft before battery saver", Mode::Text, 5)
                .unwrap();
            content_converged =
                v2_hits.iter().any(|h| h.name == "briefing.txt") && v1_hits.is_empty();
            returned_idle = !engine.content_drain.state.lock().unwrap().active;
            if content_converged && returned_idle {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        let embedded_chunks = engine.local_openai_coverage_count(&url, model);
        let embedded_v2 = saw_v2_embed.load(Ordering::Acquire);
        stop_server.store(true, Ordering::Release);
        let _ = server.join();
        engine.stop_content_drain();

        assert!(
            content_converged,
            "trailing content_job save MUST converge into FTS after low_power_mode transition"
        );
        assert!(
            returned_idle,
            "drain worker must return cleanly to idle after content-only catch-up pass"
        );
        assert!(
            !embedded_v2,
            "trailing v2 document must NOT be sent to semantic embedding while low_power_mode is active"
        );
        assert!(
            embedded_chunks < 71,
            "semantic stage must abort remaining documents under low_power_mode, got {embedded_chunks}"
        );
    }

    #[test]
    fn local_openai_embed_stage_aborts_mid_batch_on_low_power_mode_without_dropping_content() {
        use std::io::Write as _;

        let GatedLocalOpenAiServer {
            url,
            entered_rx,
            release_tx,
            saw_v2_embed,
            stop_server,
            handle: server,
        } = spawn_gated_local_openai_server();
        let model = "nomic-embed-text";

        let temp = make_temp_dir("low-power-local-openai-midbatch");
        let docs = temp.0.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let briefing = docs.join("briefing.txt");
        let write_version = |path: &Path, body: &str, secs: u64| {
            let mut f = fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(path)
                .unwrap();
            f.write_all(body.as_bytes()).unwrap();
            f.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(secs))
                .unwrap();
        };
        write_version(&briefing, "v1 baseline before midbatch\n", 1_700_000_000);
        for i in 0..70 {
            write_version(
                &docs.join(format!("doc_{i:02}.txt")),
                &format!("local openai midbatch corpus entry {i}\n"),
                1_700_000_000,
            );
        }

        let db_path = temp.0.join("index.sqlite");
        let scope = Scope {
            roots: vec![docs.clone()],
            documents: true,
            content_roots: Some(vec![docs.clone()]),
            ..Scope::default()
        };
        lumen::scan(&db_path, &scope).unwrap();
        // Pre-extract the 71 seed docs so Pass 1 enters `run_local_openai_embed_stage` immediately.
        lumen::ContentBatch::stream(&db_path, 128, &AtomicBool::new(false), |_| Ok(())).unwrap();

        let engine = EngineHandle::open(&db_path).unwrap();
        *engine.drain_cooldown_override.lock().unwrap() = Some(Duration::from_millis(50));
        *engine.low_power_override.lock().unwrap() = Some(false);
        *engine.on_battery_override.lock().unwrap() = Some(false);
        let notifier: Arc<dyn Fn(EngineEvent) + Send + Sync> = Arc::new(|_| {});
        engine.record_notifier(&notifier);
        engine.set_embedding_config(EmbeddingRuntimeConfig {
            enabled: true,
            backend: "local_openai".to_string(),
            local_openai_url: url.clone(),
            local_openai_model: model.to_string(),
            allow_lan_http: false,
        });

        entered_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("worker must enter Local OpenAI embedding batch");

        // Save v2 while embedding is active, then flip low_power_mode WITHOUT calling
        // `handle_power_status_changed` to verify `run_local_openai_embed_stage`'s own
        // mid-batch abort check stops before batch 2 AND preserves the trailing content drain.
        write_version(
            &briefing,
            "v2 midbatch low power fts beacon\n",
            1_700_000_300,
        );
        lumen::scan(&db_path, &scope).unwrap();
        engine.handle_watch_updated(&notifier);
        *engine.low_power_override.lock().unwrap() = Some(true);
        let _ = release_tx.send(());

        let deadline = Instant::now() + Duration::from_secs(10);
        let mut content_converged = false;
        let mut returned_idle = false;
        while Instant::now() < deadline {
            let v2_hits = engine
                .search("midbatch low power fts beacon", Mode::Text, 5)
                .unwrap();
            content_converged = v2_hits.iter().any(|h| h.name == "briefing.txt");
            returned_idle = !engine.content_drain.state.lock().unwrap().active;
            if content_converged && returned_idle {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        let embedded_chunks = engine.local_openai_coverage_count(&url, model);
        let embedded_v2 = saw_v2_embed.load(Ordering::Acquire);
        stop_server.store(true, Ordering::Release);
        let _ = server.join();
        engine.stop_content_drain();

        assert!(
            content_converged,
            "mid-batch low_power_mode abort must not drop pending content_job FTS convergence"
        );
        assert!(returned_idle);
        assert!(
            !embedded_v2,
            "trailing v2 document must NOT be embedded during low_power_mode"
        );
        assert!(
            embedded_chunks < 71,
            "run_local_openai_embed_stage must abort before processing remaining batches in low_power_mode, got {embedded_chunks}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_live_watcher_two_consecutive_saves_converge_content_and_semantic_while_idle() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        fn vector_for(text: &str) -> [f32; 8] {
            let lower = text.to_lowercase();
            if lower.contains("quantum") || lower.contains("entanglement") {
                [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]
            } else if lower.contains("solar") || lower.contains("photovoltaic") {
                [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]
            } else {
                [0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0]
            }
        }

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback server");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let stop_server = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop_server);
        let server = std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut buf = vec![0u8; 64 * 1024];
                        let mut n = 0usize;
                        loop {
                            match stream.read(&mut buf[n..]) {
                                Ok(0) => break,
                                Ok(k) => {
                                    n += k;
                                    if let Some(hdr_end) =
                                        buf[..n].windows(4).position(|w| w == b"\r\n\r\n")
                                    {
                                        let hdr = String::from_utf8_lossy(&buf[..hdr_end]);
                                        let content_len = hdr
                                            .lines()
                                            .find_map(|l| {
                                                let (k, v) = l.split_once(':')?;
                                                k.trim()
                                                    .eq_ignore_ascii_case("content-length")
                                                    .then(|| v.trim().parse::<usize>().ok())
                                                    .flatten()
                                            })
                                            .unwrap_or(0);
                                        if n >= hdr_end + 4 + content_len {
                                            break;
                                        }
                                    }
                                }
                                Err(err)
                                    if err.kind() == std::io::ErrorKind::WouldBlock
                                        || err.kind() == std::io::ErrorKind::TimedOut =>
                                {
                                    break;
                                }
                                Err(_) => break,
                            }
                        }
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let Some((_, body)) = req.split_once("\r\n\r\n") else {
                            continue;
                        };
                        let parsed: serde_json::Value =
                            serde_json::from_str(body).unwrap_or_default();
                        let inputs: Vec<String> = parsed["input"]
                            .as_array()
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|v| v.as_str().map(str::to_string))
                                    .collect()
                            })
                            .unwrap_or_default();
                        let data: Vec<serde_json::Value> = inputs
                            .iter()
                            .enumerate()
                            .map(|(i, text)| {
                                serde_json::json!({
                                    "index": i,
                                    "embedding": vector_for(text),
                                })
                            })
                            .collect();
                        let payload =
                            serde_json::to_string(&serde_json::json!({ "data": data })).unwrap();
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            payload.len(),
                            payload
                        );
                        let _ = stream.write_all(response.as_bytes());
                        let _ = stream.flush();
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        let url = format!("http://127.0.0.1:{port}/v1");
        let model = "nomic-embed-text";

        let temp = make_temp_dir("win-live-two-saves");
        let docs = temp.0.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let note = docs.join("live_briefing.txt");
        fs::write(docs.join("control.txt"), "Unrelated neutral baking log.\n").unwrap();
        fs::write(&note, "initial live draft\n").unwrap();

        let db_path = temp.0.join("index.sqlite");
        let scope = Scope {
            roots: vec![docs.clone()],
            documents: true,
            content_roots: Some(vec![docs.clone()]),
            ..Scope::default()
        };
        lumen::scan(&db_path, &scope).unwrap();

        let engine = EngineHandle::open(&db_path).unwrap();
        *engine.drain_cooldown_override.lock().unwrap() = Some(Duration::from_millis(1200));
        engine.set_settings_visible(false);
        *engine.low_power_override.lock().unwrap() = Some(false);
        *engine.on_battery_override.lock().unwrap() = Some(false);

        let (tx, rx) = std::sync::mpsc::channel();
        engine.ensure_background_watch(move |ev| {
            let _ = tx.send(ev);
        });
        let ready_deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let rem = ready_deadline.saturating_duration_since(Instant::now());
            assert!(
                !rem.is_zero(),
                "timed out waiting for Windows watcher Ready"
            );
            if rx.recv_timeout(rem).unwrap() == EngineEvent::Ready {
                break;
            }
        }

        engine.set_embedding_config(EmbeddingRuntimeConfig {
            enabled: true,
            backend: "local_openai".to_string(),
            local_openai_url: url.clone(),
            local_openai_model: model.to_string(),
            allow_lan_http: false,
        });
        let seed_deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < seed_deadline {
            if engine
                .search("initial live draft", Mode::Text, 5)
                .unwrap()
                .iter()
                .any(|h| h.name == "live_briefing.txt")
                && engine.local_openai_coverage_count(&url, model) >= 2
                && !engine.content_drain.state.lock().unwrap().active
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }

        // Save v1 directly on disk (Settings CLOSED, status refresh throttled for 15s).
        fs::write(&note, "v1 solar photovoltaic collector specification\n").unwrap();
        std::thread::sleep(Duration::from_millis(200));
        // Save v2 consecutively within BOTH status throttle and drain cooldown, then sit idle!
        fs::write(&note, "v2 quantum entanglement resonator blueprint\n").unwrap();

        // Filename search remains immediately responsive.
        assert!(
            engine
                .search("live_briefing.txt", Mode::Name, 5)
                .unwrap()
                .iter()
                .any(|h| h.name == "live_briefing.txt")
        );

        // Sit completely idle (no Settings, no further file events) until FTS + semantic converge to v2.
        let converge_deadline = Instant::now() + Duration::from_secs(12);
        let mut content_ok = false;
        let mut semantic_ok = false;
        while Instant::now() < converge_deadline {
            let text_v2 = engine
                .search("quantum entanglement resonator", Mode::Text, 5)
                .unwrap();
            let text_v1 = engine
                .search("solar photovoltaic collector", Mode::Text, 5)
                .unwrap();
            content_ok =
                text_v2.iter().any(|h| h.name == "live_briefing.txt") && text_v1.is_empty();
            if content_ok {
                let sem_v2 = engine
                    .search_semantic_with_config(
                        "quantum entanglement",
                        5,
                        "local_openai",
                        &url,
                        model,
                    )
                    .unwrap_or_default();
                semantic_ok = sem_v2
                    .first()
                    .is_some_and(|h| h.name == "live_briefing.txt");
                if semantic_ok && !engine.content_drain.state.lock().unwrap().active {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }

        engine.pause_watcher();
        stop_server.store(true, Ordering::Release);
        let _ = server.join();

        assert!(
            content_ok,
            "live Windows watcher failed to converge FTS content to last saved version v2 while idle"
        );
        assert!(
            semantic_ok,
            "live Windows watcher failed to converge semantic index to last saved version v2 while idle"
        );
        assert!(
            !engine.content_drain.state.lock().unwrap().active,
            "live Windows drain worker must exit back to idle after converging"
        );
    }

    #[test]
    fn apply_scope_and_reindex_persists_updates_and_clears_filename_filter() {
        let temp = make_temp_dir("filename-filter-view");
        let root = temp.0.join("workspace");
        let cache = root.join("generated-cache");
        fs::create_dir_all(&cache).unwrap();
        let kept = root.join("main.rs");
        let meta = root.join("main.rs.meta");
        let bytes = root.join("blob.bytes");
        let cached = cache.join("temp.txt");
        fs::write(&kept, "fn main() {}\n").unwrap();
        fs::write(&meta, "guid: 1\n").unwrap();
        fs::write(&bytes, "bytes\n").unwrap();
        fs::write(&cached, "cache\n").unwrap();

        let db_path = temp.0.join("index.sqlite");
        let engine = EngineHandle::open(&db_path).expect("open handle");

        let apply_and_wait = |view: IndexScopeView| {
            let (tx, rx) = std::sync::mpsc::channel();
            engine
                .apply_scope_and_reindex(view, move |evt| {
                    let _ = tx.send(evt);
                })
                .expect("apply_scope_and_reindex");
            let mut ready = false;
            while let Ok(evt) = rx.recv_timeout(std::time::Duration::from_secs(10)) {
                if evt == EngineEvent::Ready {
                    ready = true;
                    break;
                }
                assert_ne!(evt, EngineEvent::ReindexFailed, "scope reindex failed");
            }
            assert!(ready, "expected EngineEvent::Ready");
        };

        // 1. Apply filename_filter via IndexScopeView.
        apply_and_wait(IndexScopeView {
            roots: vec![root.to_string_lossy().into_owned()],
            filename_deny_extensions: vec![" .META ".into(), "byte".into()],
            filename_deny_folders: vec!["generated-cache/".into()],
            ..IndexScopeView::default()
        });

        let view = engine.current_scope_view();
        assert_eq!(view.filename_deny_extensions, vec!["meta", "byte"]);
        assert_eq!(view.filename_deny_folders, vec!["generated-cache"]);
        let main_hits = engine.search("main.rs", Mode::Name, 10).unwrap();
        assert!(main_hits.iter().any(|h| h.name == "main.rs"));
        assert!(!main_hits.iter().any(|h| h.name == "main.rs.meta"));
        assert!(
            engine
                .search("blob.bytes", Mode::Name, 10)
                .unwrap()
                .iter()
                .any(|h| h.name == "blob.bytes")
        );
        assert!(
            engine
                .search("temp.txt", Mode::Name, 10)
                .unwrap()
                .is_empty()
        );

        // 2. Content-only change preserves filename_filter on the fast content-scope path.
        apply_and_wait(IndexScopeView {
            roots: vec![root.to_string_lossy().into_owned()],
            documents: true,
            content_roots: vec![root.to_string_lossy().into_owned()],
            filename_deny_extensions: vec!["meta".into(), "byte".into()],
            filename_deny_folders: vec!["generated-cache".into()],
            ..IndexScopeView::default()
        });
        let view_after_content = engine.current_scope_view();
        assert_eq!(
            view_after_content.filename_deny_extensions,
            vec!["meta", "byte"]
        );
        assert_eq!(
            view_after_content.filename_deny_folders,
            vec!["generated-cache"]
        );
        assert!(
            !engine
                .search("main.rs.meta", Mode::Name, 10)
                .unwrap()
                .iter()
                .any(|h| h.name == "main.rs.meta")
        );

        // 3. Clearing filename_filter triggers a name-scope rescan and restores `.meta`.
        apply_and_wait(IndexScopeView {
            roots: vec![root.to_string_lossy().into_owned()],
            documents: true,
            content_roots: vec![root.to_string_lossy().into_owned()],
            filename_deny_extensions: Vec::new(),
            filename_deny_folders: Vec::new(),
            ..IndexScopeView::default()
        });
        let cleared = engine.current_scope_view();
        assert!(cleared.filename_deny_extensions.is_empty());
        assert!(cleared.filename_deny_folders.is_empty());
        assert!(
            engine
                .search("main.rs.meta", Mode::Name, 10)
                .unwrap()
                .iter()
                .any(|h| h.name == "main.rs.meta")
        );
    }

    #[test]
    fn battery_power_pauses_heavy_embed_while_keeping_content_drain_active() {
        use std::io::Write as _;

        let GatedLocalOpenAiServer {
            url,
            entered_rx,
            release_tx,
            stop_server,
            handle: server,
            ..
        } = spawn_gated_local_openai_server();
        let model = "nomic-embed-text";

        let temp = make_temp_dir("battery-defers-heavy-keeps-content");
        let docs = temp.0.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let note = docs.join("battery_note.txt");
        {
            let mut f = fs::File::create(&note).unwrap();
            f.write_all(b"battery first content extraction beacon\n")
                .unwrap();
        }

        let db_path = temp.0.join("index.sqlite");
        let scope = Scope {
            roots: vec![docs.clone()],
            documents: true,
            content_roots: Some(vec![docs.clone()]),
            ..Scope::default()
        };
        lumen::scan(&db_path, &scope).unwrap();

        let engine = EngineHandle::open(&db_path).unwrap();
        *engine.drain_cooldown_override.lock().unwrap() = Some(Duration::from_millis(50));
        *engine.on_battery_override.lock().unwrap() = Some(true);
        *engine.low_power_override.lock().unwrap() = Some(false);
        let notifier: Arc<dyn Fn(EngineEvent) + Send + Sync> = Arc::new(|_| {});
        engine.record_notifier(&notifier);
        engine.set_embedding_config(EmbeddingRuntimeConfig {
            enabled: true,
            backend: "local_openai".to_string(),
            local_openai_url: url.clone(),
            local_openai_model: model.to_string(),
            allow_lan_http: false,
        });

        let deadline = Instant::now() + Duration::from_secs(10);
        let mut content_converged = false;
        let mut returned_idle = false;
        while Instant::now() < deadline {
            let hits = engine
                .search("battery first content extraction beacon", Mode::Text, 5)
                .unwrap();
            content_converged = hits.iter().any(|h| h.name == "battery_note.txt");
            returned_idle = !engine.content_drain.state.lock().unwrap().active;
            if content_converged && returned_idle {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        let status = engine.refresh_cached_status();
        let embedded_chunks = engine.local_openai_coverage_count(&url, model);
        let server_called = entered_rx.try_recv().is_ok();
        let _ = release_tx.send(());
        stop_server.store(true, Ordering::Release);
        let _ = server.join();
        engine.stop_content_drain();

        assert!(
            content_converged,
            "content extraction must remain active and converge into FTS on battery power"
        );
        assert!(
            returned_idle,
            "drain worker must return to idle after content-only pass on battery"
        );
        assert!(
            !server_called && embedded_chunks == 0,
            "heavy semantic embedding must be deferred on battery by default, got {embedded_chunks}"
        );
        assert!(
            status.battery_paused,
            "IndexStatusView.battery_paused must be true when on battery with pending heavy work"
        );
        assert!(
            !status.allow_heavy_on_battery,
            "allow_heavy_on_battery must default to false"
        );
    }

    #[test]
    fn battery_override_resumes_heavy_low_power_still_preempts_and_ac_auto_resets() {
        use std::io::Write as _;

        let GatedLocalOpenAiServer {
            url,
            entered_rx,
            release_tx,
            saw_v2_embed,
            stop_server,
            handle: server,
        } = spawn_gated_local_openai_server();
        let model = "nomic-embed-text";

        let temp = make_temp_dir("battery-override-low-power-ac-reset");
        let docs = temp.0.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let briefing = docs.join("briefing.txt");
        let write_version = |path: &Path, body: &str, secs: u64| {
            let mut f = fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(path)
                .unwrap();
            f.write_all(body.as_bytes()).unwrap();
            f.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(secs))
                .unwrap();
        };
        write_version(&briefing, "v1 battery override seed doc\n", 1_700_000_000);
        let db_path = temp.0.join("index.sqlite");
        let scope = Scope {
            roots: vec![docs.clone()],
            documents: true,
            content_roots: Some(vec![docs.clone()]),
            ..Scope::default()
        };
        lumen::scan(&db_path, &scope).unwrap();
        lumen::ContentBatch::stream(&db_path, 64, &AtomicBool::new(false), |_| Ok(())).unwrap();

        let engine = EngineHandle::open(&db_path).unwrap();
        *engine.drain_cooldown_override.lock().unwrap() = Some(Duration::from_millis(50));
        *engine.on_battery_override.lock().unwrap() = Some(true);
        *engine.low_power_override.lock().unwrap() = Some(false);
        let updated_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let updated_count_cb = Arc::clone(&updated_count);
        let notifier: Arc<dyn Fn(EngineEvent) + Send + Sync> = Arc::new(move |ev| {
            if ev == EngineEvent::Updated {
                updated_count_cb.fetch_add(1, Ordering::Relaxed);
            }
        });
        engine.record_notifier(&notifier);
        engine.set_embedding_config(EmbeddingRuntimeConfig {
            enabled: true,
            backend: "local_openai".to_string(),
            local_openai_url: url.clone(),
            local_openai_model: model.to_string(),
            allow_lan_http: false,
        });

        // 1. On battery without override: heavy work is deferred and status reports battery_paused.
        assert!(engine.should_defer_heavy_work());
        assert!(engine.status().battery_paused);
        assert_eq!(engine.local_openai_coverage_count(&url, model), 0);

        // 2. Single-session override resumes heavy semantic embedding on battery.
        let before_events = updated_count.load(Ordering::Relaxed);
        engine.set_allow_heavy_on_battery(true);
        assert!(
            updated_count.load(Ordering::Relaxed) > before_events,
            "set_allow_heavy_on_battery must emit EngineEvent::Updated"
        );
        assert!(!engine.should_defer_heavy_work());
        let st_override = engine.status();
        assert!(st_override.allow_heavy_on_battery);
        assert!(!st_override.battery_paused);

        entered_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("override on battery must resume Local OpenAI embedding stage");
        let _ = release_tx.send(());

        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if engine.local_openai_coverage_count(&url, model) >= 1
                && !engine.content_drain.state.lock().unwrap().active
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            engine.local_openai_coverage_count(&url, model) >= 1,
            "heavy embedding must complete on battery once allow_heavy_on_battery is true"
        );

        // 3. OS Low Power Mode STILL preempts heavy work even when allow_heavy_on_battery == true.
        *engine.low_power_override.lock().unwrap() = Some(true);
        engine.handle_power_status_changed();
        assert!(
            engine.should_defer_heavy_work(),
            "low_power_mode must still defer heavy work even when allow_heavy_on_battery == true"
        );
        assert!(
            !engine.status().battery_paused,
            "battery_paused must be false under OS low_power_mode (cannot be overridden by battery button)"
        );

        write_version(
            &briefing,
            "v2 low power preempts override fts convergence beacon\n",
            1_700_000_200,
        );
        lumen::scan(&db_path, &scope).unwrap();
        engine.handle_watch_updated(&notifier);

        let lp_deadline = Instant::now() + Duration::from_secs(10);
        let mut v2_content_ready = false;
        while Instant::now() < lp_deadline {
            let hits = engine
                .search(
                    "low power preempts override fts convergence beacon",
                    Mode::Text,
                    5,
                )
                .unwrap();
            v2_content_ready = hits.iter().any(|h| h.name == "briefing.txt");
            if v2_content_ready && !engine.content_drain.state.lock().unwrap().active {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            v2_content_ready,
            "v2 content extraction must still converge under low_power_mode"
        );
        assert!(
            !saw_v2_embed.load(Ordering::Acquire),
            "v2 must NOT be embedded while low_power_mode is active even with allow_heavy_on_battery == true"
        );

        // 4. Returning to AC power auto-resets allow_heavy_on_battery back to false and resumes embedding.
        *engine.on_battery_override.lock().unwrap() = Some(false);
        *engine.low_power_override.lock().unwrap() = Some(false);
        engine.handle_power_status_changed();
        assert!(
            !engine.allow_heavy_on_battery.load(Ordering::Acquire),
            "returning to AC power must auto-reset allow_heavy_on_battery back to false"
        );
        let st_ac = engine.status();
        assert!(!st_ac.allow_heavy_on_battery);
        assert!(!st_ac.battery_paused);

        let ac_deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < ac_deadline {
            if saw_v2_embed.load(Ordering::Acquire)
                && !engine.content_drain.state.lock().unwrap().active
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        let v2_embedded_on_ac = saw_v2_embed.load(Ordering::Acquire);
        stop_server.store(true, Ordering::Release);
        let _ = server.join();
        engine.stop_content_drain();

        assert!(
            v2_embedded_on_ac,
            "returning to AC power must automatically resume pending semantic embedding"
        );
    }

    #[test]
    fn battery_transition_mid_embed_preempts_heavy_stage_and_preserves_content_drain() {
        use std::io::Write as _;

        let GatedLocalOpenAiServer {
            url,
            entered_rx,
            release_tx,
            saw_v2_embed,
            stop_server,
            handle: server,
        } = spawn_gated_local_openai_server();
        let model = "nomic-embed-text";

        let temp = make_temp_dir("ac-to-battery-mid-embed");
        let docs = temp.0.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let briefing = docs.join("briefing.txt");
        let write_version = |path: &Path, body: &str, secs: u64| {
            let mut f = fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(path)
                .unwrap();
            f.write_all(body.as_bytes()).unwrap();
            f.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(secs))
                .unwrap();
        };
        write_version(&briefing, "v1 baseline on ac power\n", 1_700_000_000);
        for i in 0..70 {
            write_version(
                &docs.join(format!("doc_{i:02}.txt")),
                &format!("ac to battery corpus paragraph {i}\n"),
                1_700_000_000,
            );
        }

        let db_path = temp.0.join("index.sqlite");
        let scope = Scope {
            roots: vec![docs.clone()],
            documents: true,
            content_roots: Some(vec![docs.clone()]),
            ..Scope::default()
        };
        lumen::scan(&db_path, &scope).unwrap();
        lumen::ContentBatch::stream(&db_path, 128, &AtomicBool::new(false), |_| Ok(())).unwrap();

        let engine = EngineHandle::open(&db_path).unwrap();
        *engine.drain_cooldown_override.lock().unwrap() = Some(Duration::from_millis(50));
        *engine.low_power_override.lock().unwrap() = Some(false);
        *engine.on_battery_override.lock().unwrap() = Some(false);
        let notifier: Arc<dyn Fn(EngineEvent) + Send + Sync> = Arc::new(|_| {});
        engine.record_notifier(&notifier);
        engine.set_embedding_config(EmbeddingRuntimeConfig {
            enabled: true,
            backend: "local_openai".to_string(),
            local_openai_url: url.clone(),
            local_openai_model: model.to_string(),
            allow_lan_http: false,
        });

        entered_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("worker must enter Local OpenAI embedding batch on AC");

        write_version(
            &briefing,
            "v2 unplugged battery fts convergence beacon\n",
            1_700_000_200,
        );
        lumen::scan(&db_path, &scope).unwrap();
        engine.handle_watch_updated(&notifier);

        // Unplug AC while semantic embedding is mid-flight.
        *engine.on_battery_override.lock().unwrap() = Some(true);
        let started = Instant::now();
        engine.handle_power_status_changed();
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "handle_power_status_changed must preempt via heavy_stop without blocking"
        );
        assert!(
            engine.content_drain.state.lock().unwrap().pending,
            "unplugging AC must preserve pending content_job drain"
        );

        let _ = release_tx.send(());

        let deadline = Instant::now() + Duration::from_secs(10);
        let mut content_converged = false;
        let mut returned_idle = false;
        while Instant::now() < deadline {
            let v2_hits = engine
                .search("unplugged battery fts convergence beacon", Mode::Text, 5)
                .unwrap();
            content_converged = v2_hits.iter().any(|h| h.name == "briefing.txt");
            returned_idle = !engine.content_drain.state.lock().unwrap().active;
            if content_converged && returned_idle {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        let embedded_chunks = engine.local_openai_coverage_count(&url, model);
        let embedded_v2 = saw_v2_embed.load(Ordering::Acquire);
        stop_server.store(true, Ordering::Release);
        let _ = server.join();
        engine.stop_content_drain();

        assert!(
            content_converged,
            "trailing content_job save must converge into FTS after unplugging AC"
        );
        assert!(returned_idle);
        assert!(
            !embedded_v2,
            "trailing v2 doc must NOT be semantically embedded after unplugging AC"
        );
        assert!(
            embedded_chunks < 71,
            "semantic stage must abort remaining batches after unplugging AC, got {embedded_chunks}"
        );
    }

    #[test]
    fn local_openai_embedding_policy_gates_lan_and_always_rejects_public_http() {
        let model = "nomic-embed-text";

        // Default LoopbackOnly rejects private LAN HTTP endpoints before connecting.
        let lan_loopback_err = test_local_openai_embedding_with_policy(
            "http://192.168.1.50:11434/v1",
            model,
            LocalHttpPolicy::LoopbackOnly,
        )
        .expect_err("LoopbackOnly must reject RFC 1918 HTTP");
        assert!(
            lan_loopback_err.to_ascii_lowercase().contains("rejected")
                || lan_loopback_err.to_ascii_lowercase().contains("loopback"),
            "unexpected error: {lan_loopback_err}"
        );

        // Even with LoopbackAndPrivateLan, public IPs, metadata/link-local, 0.0.0.0, public domains,
        // and https:// are strictly rejected for local OpenAI embeddings.
        for bad_url in [
            "http://8.8.8.8:11434/v1",
            "http://169.254.169.254/v1",
            "http://0.0.0.0:11434/v1",
            "http://example.com/v1",
            "https://api.openai.com/v1",
        ] {
            let err = test_local_openai_embedding_with_policy(
                bad_url,
                model,
                LocalHttpPolicy::LoopbackAndPrivateLan,
            )
            .expect_err(&format!("must reject {bad_url}"));
            assert!(
                !err.to_ascii_lowercase().contains("connect"),
                "{bad_url} must be rejected at policy validation before TCP connect, got: {err}"
            );
        }

        // Syntax/policy validation for LAN endpoints accepts RFC1918, ULA, and .local when enabled.
        for lan_url in [
            "http://192.168.1.50:11434/v1",
            "http://10.0.0.8:8000/v1",
            "http://172.20.1.5:11434/v1",
            "http://[fd12:3456::1]:11434/v1",
            "http://ollama.local:11434/v1",
        ] {
            assert!(
                lumen::validate_local_http_url_syntax(lan_url, LocalHttpPolicy::LoopbackOnly)
                    .is_err(),
                "{lan_url} must fail under LoopbackOnly"
            );
            assert!(
                lumen::validate_local_http_url_syntax(
                    lan_url,
                    LocalHttpPolicy::LoopbackAndPrivateLan
                )
                .is_ok(),
                "{lan_url} must pass syntax validation under LoopbackAndPrivateLan"
            );
        }
    }

    #[test]
    fn validate_scope_view_and_localize_index_error_cover_volume_roots_and_no_cli_flags() {
        assert!(is_volume_root_path_str(r"C:\"));
        assert!(is_volume_root_path_str(r"D:"));
        assert!(is_volume_root_path_str(r"\\?\E:\"));
        assert!(is_volume_root_path_str("/"));
        assert!(!is_volume_root_path_str(r"D:\Work"));

        let vol_in_content = IndexScopeView {
            content_roots: vec![r"C:\".to_string()],
            ..IndexScopeView::default()
        };
        let err_zh = validate_scope_view(&vol_in_content, true).unwrap_err();
        let err_en = validate_scope_view(&vol_in_content, false).unwrap_err();
        assert!(err_zh.contains("正文内容目录"));
        assert!(!err_zh.contains("--content-root"));
        assert!(!err_en.contains("--content-root"));

        let docs_with_whole_drives = IndexScopeView {
            roots: vec![r"C:\".to_string(), r"D:\".to_string()],
            documents: true,
            content_roots: Vec::new(),
            ..IndexScopeView::default()
        };
        let docs_err_zh = validate_scope_view(&docs_with_whole_drives, true).unwrap_err();
        let docs_err_en = validate_scope_view(&docs_with_whole_drives, false).unwrap_err();
        assert!(docs_err_zh.contains("内容目录"));
        assert!(!docs_err_zh.contains("--content-root"));
        assert!(!docs_err_en.contains("--content-root"));

        let ocr_without_content = IndexScopeView {
            documents: true,
            image_ocr: true,
            content_roots: Vec::new(),
            ..IndexScopeView::default()
        };
        assert!(validate_scope_view(&ocr_without_content, true).is_err());

        let sanitized_zh = localize_index_error(
            "document indexing requires an explicit folder; pass --content-root",
            true,
        );
        let sanitized_en = localize_index_error(
            "document indexing requires an explicit folder; pass --content-root",
            false,
        );
        assert!(sanitized_zh.contains("内容目录"));
        assert!(!sanitized_zh.contains("--content-root"));
        assert!(!sanitized_en.contains("--content-root"));
        assert_eq!(localize_index_error(&sanitized_en, true), sanitized_zh);
    }

    #[test]
    fn apply_scope_failure_clears_scan_progress_and_survives_watcher_ready() {
        let temp = make_temp_dir("scope-failure-preserve-error");
        let docs = temp.0.join("docs");
        fs::create_dir_all(&docs).unwrap();
        fs::write(docs.join("hello.txt"), "hello world").unwrap();
        let db_path = temp.0.join("index.sqlite");
        let engine = EngineHandle::open(&db_path).expect("open engine");

        let (tx, rx) = std::sync::mpsc::channel();
        let bad_root = if cfg!(windows) {
            r"C:\".to_string()
        } else {
            "/".to_string()
        };
        engine
            .apply_scope_and_reindex(
                IndexScopeView {
                    roots: vec![docs.to_string_lossy().into_owned()],
                    documents: true,
                    content_roots: vec![bad_root],
                    ..IndexScopeView::default()
                },
                move |evt| {
                    let _ = tx.send(evt);
                },
            )
            .expect("spawn scope apply");

        let mut saw_failed = false;
        while let Ok(evt) = rx.recv_timeout(Duration::from_secs(10)) {
            if evt == EngineEvent::ReindexFailed {
                saw_failed = true;
                break;
            }
        }
        assert!(saw_failed, "expected EngineEvent::ReindexFailed");

        let failed_status = engine.status();
        assert!(
            failed_status.scan_progress.is_none(),
            "failed scope apply must clear stuck scan_progress"
        );
        assert_eq!(failed_status.watcher_state, "error");
        assert!(failed_status.watcher_error.is_some());
        assert!(failed_status.message.is_some());
        assert!(
            !failed_status
                .watcher_error
                .as_deref()
                .unwrap_or("")
                .contains("--content-root")
        );

        // Simulated watcher startup / Ready event right after failure must NOT wipe the error.
        engine.mark_watcher_starting();
        engine.apply_watcher_ready_state();
        let after_ready = engine.status();
        assert_eq!(after_ready.watcher_state, "error");
        assert_eq!(after_ready.watcher_error, failed_status.watcher_error);
        assert_eq!(after_ready.message, failed_status.message);

        // Subsequent valid scope apply clears the preserved error cleanly.
        let (tx_ok, rx_ok) = std::sync::mpsc::channel();
        engine
            .apply_scope_and_reindex(
                IndexScopeView {
                    roots: vec![docs.to_string_lossy().into_owned()],
                    documents: false,
                    content_roots: Vec::new(),
                    ..IndexScopeView::default()
                },
                move |evt| {
                    let _ = tx_ok.send(evt);
                },
            )
            .expect("apply valid scope");
        let mut saw_ready = false;
        while let Ok(evt) = rx_ok.recv_timeout(Duration::from_secs(10)) {
            if evt == EngineEvent::Ready {
                saw_ready = true;
                break;
            }
            assert_ne!(evt, EngineEvent::ReindexFailed);
        }
        assert!(saw_ready, "expected EngineEvent::Ready after valid scope");
        let recovered = engine.status();
        assert!(recovered.watcher_error.is_none());
    }

    #[test]
    fn begin_gemma_uninstall_guard_blocks_warmup_and_resets_on_drop() {
        let temp = make_temp_dir("gemma-uninstall-guard");
        let docs = temp.0.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let db = temp.0.join("index.sqlite");
        let engine = EngineHandle::open(&db).unwrap();
        engine.index_directory(&docs, false).unwrap();

        assert!(!engine.gemma_stop_requested.load(Ordering::Acquire));
        {
            let _guard = engine.begin_gemma_uninstall();
            assert!(engine.gemma_stop_requested.load(Ordering::Acquire));
            assert!(!engine.warm_gemma_session().unwrap());
            assert!(engine.search_semantic("hello", 5).unwrap().is_empty());
            assert!(engine.search_images("cat", 5).unwrap().is_empty());
            assert!(engine.run_gemma_index_now().is_err());
        }
        assert!(!engine.gemma_stop_requested.load(Ordering::Acquire));
    }

    #[test]
    fn file_indexing_disabled_unloads_sessions_preserves_db_and_reloads_on_enable() {
        let temp = make_temp_dir("file-indexing-master-toggle");
        let docs = temp.0.join("docs");
        fs::create_dir_all(&docs).unwrap();
        fs::write(docs.join("quarterly_budget.txt"), "q4 budget forecast").unwrap();
        let db = temp.0.join("index.sqlite");

        let engine = EngineHandle::open(&db).unwrap();
        engine.index_directory(&docs, true).unwrap();
        assert!(engine.has_loaded_session());
        let initial_hits = engine.search("quarterly_budget", Mode::Name, 10).unwrap();
        assert!(
            !initial_hits.is_empty(),
            "expected file hit before disabling"
        );

        // Warm slow session as well.
        let _ = engine.search_lane_slow("forecast", Mode::Text, 10).unwrap();
        assert!(engine.has_loaded_slow_session());

        // Disable file indexing -> drops sessions, preserves DB file, short-circuits all searches.
        engine.set_file_indexing_enabled(false);
        assert!(!engine.file_indexing_enabled());
        assert!(
            !engine.has_loaded_session(),
            "primary session must be unloaded"
        );
        assert!(
            !engine.has_loaded_slow_session(),
            "slow session must be unloaded"
        );
        assert!(db.exists(), "on-disk SQLite DB must be preserved untouched");

        assert!(
            engine
                .search("quarterly_budget", Mode::Name, 10)
                .unwrap()
                .is_empty()
        );
        assert!(
            engine
                .search_lane_slow("forecast", Mode::Text, 10)
                .unwrap()
                .is_empty()
        );
        assert!(engine.recent_files(5).is_empty());
        assert!(engine.recent_files_if_ready(5).is_none());
        assert!(engine.search_semantic("forecast", 5).unwrap().is_empty());
        assert!(engine.search_images("budget", 5).unwrap().is_empty());
        assert!(
            !engine.has_loaded_session(),
            "searches must not reopen primary session"
        );
        assert!(
            !engine.has_loaded_slow_session(),
            "slow search must not reopen slow session"
        );

        let st_off = engine.refresh_cached_status();
        assert!(!st_off.file_indexing_enabled);
        assert!(!st_off.ready);
        assert!(!st_off.indexing);
        assert_eq!(st_off.watcher_state, "disabled");
        assert!(st_off.message.is_none());

        // Cold open with `file_indexing_enabled = false` must NOT open SearchSession at startup.
        let cold_off = EngineHandle::open_with_indexing(&db, false).unwrap();
        assert!(!cold_off.file_indexing_enabled());
        assert!(!cold_off.has_loaded_session());
        assert_eq!(cold_off.session_open_count.load(Ordering::Acquire), 0);

        // Re-enable -> reloads SearchSession and file search works again.
        engine.set_file_indexing_enabled(true);
        assert!(engine.file_indexing_enabled());
        assert!(engine.has_loaded_session());
        let restored_hits = engine.search("quarterly_budget", Mode::Name, 10).unwrap();
        assert!(
            !restored_hits.is_empty(),
            "expected file hit after re-enabling"
        );
        assert!(engine.status().file_indexing_enabled);
    }

    #[test]
    fn image_search_ready_honors_indexing_flag_and_o1_has_image_vectors() {
        let temp = make_temp_dir("engine-img-ready-o1");
        let photos = temp.0.join("photos");
        fs::create_dir_all(&photos).unwrap();
        fs::write(photos.join("deer.jpg"), "fixture").unwrap();
        let db = temp.0.join("index.sqlite");
        let engine = EngineHandle::open(&db).unwrap();
        engine.index_directory(&photos, false).unwrap();

        assert!(!lumen::has_image_vectors(&db).unwrap());
        assert!(!engine.is_image_session_warm());
        engine.set_file_indexing_enabled(false);
        assert!(!engine.image_search_ready());
        assert_eq!(
            engine
                .try_search_images_cached("deer", 5)
                .unwrap()
                .unwrap()
                .len(),
            0
        );
    }
}
