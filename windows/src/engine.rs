//! In-process handle to `lumen`'s persistent `SearchSession` and background indexer.

use crate::protocol::{ExternalVolumeView, FileDiagnosisView, IndexScopeView, IndexStatusView};
use anyhow::Result;
use lumen::{
    DiagnoseReason, GemmaSearchSession, Hit, LocalOpenAiConfig, LocalOpenAiWorker, Mode, ScanStats,
    Scope, SearchSession, SemanticSearchSession, scan,
};
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const GEMMA_IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const WATCH_CONTENT_DRAIN_COOLDOWN: Duration = Duration::from_secs(2);

/// Lifecycle notifications emitted by the background indexer / file watcher.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineEvent {
    Ready,
    Updated,
    ReindexFailed,
}

#[derive(Debug, Default)]
struct EngineRuntimeState {
    indexing: bool,
    message: Option<String>,
    watch_started: bool,
}

#[derive(Default)]
struct WatchControl {
    stop: Option<Arc<AtomicBool>>,
    thread: Option<JoinHandle<()>>,
    notifier: Option<Arc<dyn Fn(EngineEvent) + Send + Sync>>,
}

#[derive(Default)]
struct ContentDrainControl {
    stop: Option<Arc<AtomicBool>>,
    thread: Option<JoinHandle<()>>,
    last_started: Option<Instant>,
}

/// Persistent in-process search session handle backed by `lumen`.
#[derive(Clone)]
pub struct EngineHandle {
    db_path: PathBuf,
    session: Arc<Mutex<Option<SearchSession>>>,
    slow_session: Arc<Mutex<Option<SearchSession>>>,
    gemma_session: Arc<Mutex<Option<GemmaSearchSession>>>,
    local_openai_session: Arc<Mutex<Option<(LocalOpenAiConfig, SemanticSearchSession)>>>,
    last_gemma_used: Arc<Mutex<Option<Instant>>>,
    gemma_reaper_running: Arc<AtomicBool>,
    gemma_reaper_signal: Arc<(Mutex<bool>, Condvar)>,
    state: Arc<Mutex<EngineRuntimeState>>,
    cached_status_view: Arc<Mutex<Option<IndexStatusView>>>,
    reindexing: Arc<AtomicBool>,
    write_lock: Arc<Mutex<()>>,
    watch_control: Arc<Mutex<WatchControl>>,
    content_drain: Arc<Mutex<ContentDrainControl>>,
    #[cfg(test)]
    session_open_count: Arc<std::sync::atomic::AtomicUsize>,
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

    pub fn open(db_path: &Path) -> Result<Self> {
        let session = if db_path.exists() {
            Some(SearchSession::open(db_path)?)
        } else {
            None
        };
        #[cfg(test)]
        let initial_opens = usize::from(session.is_some());
        let initial_status = Self::build_status_from_session(session.as_ref(), false, None);
        Ok(Self {
            db_path: db_path.to_path_buf(),
            session: Arc::new(Mutex::new(session)),
            slow_session: Arc::new(Mutex::new(None)),
            gemma_session: Arc::new(Mutex::new(None)),
            local_openai_session: Arc::new(Mutex::new(None)),
            last_gemma_used: Arc::new(Mutex::new(None)),
            gemma_reaper_running: Arc::new(AtomicBool::new(false)),
            gemma_reaper_signal: Arc::new((Mutex::new(false), Condvar::new())),
            state: Arc::new(Mutex::new(EngineRuntimeState::default())),
            cached_status_view: Arc::new(Mutex::new(Some(initial_status))),
            reindexing: Arc::new(AtomicBool::new(false)),
            write_lock: Arc::new(Mutex::new(())),
            watch_control: Arc::new(Mutex::new(WatchControl::default())),
            content_drain: Arc::new(Mutex::new(ContentDrainControl::default())),
            #[cfg(test)]
            session_open_count: Arc::new(std::sync::atomic::AtomicUsize::new(initial_opens)),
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

    /// Drops `gemma_session` if it has been inactive for at least 5 minutes.
    pub fn evict_idle_gemma_session(&self) -> bool {
        self.evict_idle_gemma_session_after(GEMMA_IDLE_TIMEOUT)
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
                    let _ = handle.evict_idle_gemma_session_after(GEMMA_IDLE_TIMEOUT);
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
        let stats_res = scan(&self.db_path, &scope);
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
        {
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
                stop.store(true, Ordering::Release);
            }
            wc.thread.take()
        };
        if let Some(join) = handle {
            let _ = join.join();
        }
    }

    /// Respawns the background watcher thread if `ensure_background_watch` was previously active.
    fn resume_watcher(&self) {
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
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let handle = self.clone();
        if let Ok(join) = std::thread::Builder::new()
            .name("lumen-win-engine-watch".to_string())
            .spawn(move || {
                handle.run_windows_watch_loop(stop_bg, notifier);
            })
        {
            wc.stop = Some(stop);
            wc.thread = Some(join);
        }
    }

    fn stop_content_drain(&self) {
        let handle = {
            let mut cd = self.content_drain.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(stop) = cd.stop.take() {
                stop.store(true, Ordering::Release);
            }
            cd.thread.take()
        };
        if let Some(join) = handle {
            let _ = join.join();
        }
    }

    fn maybe_start_content_drain(
        &self,
        notifier: Option<Arc<dyn Fn(EngineEvent) + Send + Sync>>,
        throttle: bool,
    ) {
        if !self.db_path.exists() || self.reindexing.load(Ordering::Acquire) {
            return;
        }
        let has_docs = self
            .saved_scope()
            .is_some_and(|s| s.documents && s.content_roots.is_some());
        if !has_docs {
            return;
        }

        let mut cd = self.content_drain.lock().unwrap_or_else(|e| e.into_inner());
        if cd.thread.as_ref().is_some_and(|t| t.is_finished()) {
            cd.stop = None;
            if let Some(finished) = cd.thread.take() {
                let _ = finished.join();
            }
        }
        if cd.thread.is_some() {
            return;
        }
        if throttle
            && cd
                .last_started
                .is_some_and(|last| last.elapsed() < WATCH_CONTENT_DRAIN_COOLDOWN)
        {
            return;
        }

        let stop = Arc::new(AtomicBool::new(false));
        let stop_worker = Arc::clone(&stop);
        let handle = self.clone();
        cd.last_started = Some(Instant::now());
        if let Ok(join) = std::thread::Builder::new()
            .name("lumen-win-content-drain".to_string())
            .spawn(move || {
                let _ = lumen::ContentBatch::stream(&handle.db_path, 64, &stop_worker, |batch| {
                    if batch.processed > 0 {
                        let _ = handle.refresh_cached_status();
                        if let Some(ref notify) = notifier {
                            notify(EngineEvent::Updated);
                        }
                    }
                    if batch.pending == 0
                        || (batch.processed == 0 && batch.skipped == 0)
                        || handle.reindexing.load(Ordering::Acquire)
                    {
                        stop_worker.store(true, Ordering::Release);
                    }
                    Ok(())
                });
            })
        {
            cd.stop = Some(stop);
            cd.thread = Some(join);
        }
    }

    #[cfg(windows)]
    fn run_windows_watch_loop(
        &self,
        stop: Arc<AtomicBool>,
        notifier: Arc<dyn Fn(EngineEvent) + Send + Sync>,
    ) {
        if stop.load(Ordering::Acquire) {
            return;
        }
        if let Some(parent) = self.db_path.parent()
            && !parent.as_os_str().is_empty()
            && let Err(err) = fs::create_dir_all(parent)
        {
            self.set_runtime_state(
                false,
                Some(format!("Failed to prepare index directory: {err}")),
            );
            let _ = self.refresh_cached_status();
            notifier(EngineEvent::ReindexFailed);
            return;
        }

        if !self.db_path.exists() {
            self.set_runtime_state(true, Some("Indexing local files...".to_string()));
            notifier(EngineEvent::Updated);
            let initial_scope = Self::default_scope();
            match scan(&self.db_path, &initial_scope) {
                Ok(_) => {
                    let _ = self.reload();
                    self.set_runtime_state(false, None);
                    let _ = self.refresh_cached_status();
                    notifier(EngineEvent::Ready);
                }
                Err(err) => {
                    if !stop.load(Ordering::Acquire) {
                        self.set_runtime_state(false, Some(format!("Initial scan failed: {err}")));
                        let _ = self.refresh_cached_status();
                        notifier(EngineEvent::ReindexFailed);
                    }
                    return;
                }
            }
        }

        if stop.load(Ordering::Acquire) {
            return;
        }

        let watch_scope = if self.db_path.exists() {
            Scope::default()
        } else {
            Self::default_scope()
        };

        let stop_cb = Arc::clone(&stop);
        let result = lumen::watch_with_stop(
            &self.db_path,
            &watch_scope,
            None,
            true,
            Some(Arc::clone(&stop)),
            |event| {
                if stop_cb.load(Ordering::Acquire) {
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
                        self.set_runtime_state(false, None);
                        let _ = self.refresh_cached_status();
                        self.maybe_start_content_drain(Some(Arc::clone(&notifier)), false);
                        notifier(EngineEvent::Ready);
                    }
                    lumen::WatchEvent::Updated => {
                        let _ = self.reload();
                        self.set_runtime_state(false, None);
                        let _ = self.refresh_cached_status();
                        self.maybe_start_content_drain(Some(Arc::clone(&notifier)), true);
                        notifier(EngineEvent::Updated);
                    }
                }
                Ok(())
            },
        );

        if let Err(err) = result
            && !stop.load(Ordering::Acquire)
        {
            self.set_runtime_state(false, Some(format!("Background watcher stopped: {err}")));
            let _ = self.refresh_cached_status();
            notifier(EngineEvent::ReindexFailed);
        }
    }

    /// Triggers an asynchronous reindex of the configured/default scope without blocking UI.
    pub fn trigger_reindex<F>(&self, on_event: F)
    where
        F: Fn(EngineEvent) + Send + Sync + 'static,
    {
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
        let notifier_worker = Arc::clone(&notifier);

        if std::thread::Builder::new()
            .name("lumen-win-reindex".to_string())
            .spawn(move || {
                let mut _reset = Some(reset);
                let write_guard = handle.write_lock.lock().unwrap_or_else(|e| e.into_inner());
                handle.pause_watcher();
                handle.set_runtime_state(true, Some("Reindexing...".to_string()));
                notifier_worker(EngineEvent::Updated);

                if let Some(parent) = handle.db_path.parent()
                    && !parent.as_os_str().is_empty()
                    && let Err(err) = fs::create_dir_all(parent)
                {
                    handle.set_runtime_state(false, Some(format!("Reindex failed: {err}")));
                    let _ = handle.refresh_cached_status();
                    handle.resume_watcher();
                    drop(write_guard);
                    drop(_reset.take());
                    notifier_worker(EngineEvent::ReindexFailed);
                    return;
                }

                let scope = handle.saved_scope().unwrap_or_else(Self::default_scope);

                let scan_res = scan(&handle.db_path, &scope);
                let mut needs_more_content = false;
                if scan_res.is_ok() && scope.documents && scope.content_roots.is_some() {
                    needs_more_content = lumen::index_content(&handle.db_path, 64)
                        .is_ok_and(|batch| batch.pending > 0);
                }
                match scan_res {
                    Ok(_) => {
                        let _ = handle.reload();
                        handle.invalidate_slow_session();
                        handle.set_runtime_state(false, None);
                        let _ = handle.refresh_cached_status();
                        handle.resume_watcher();
                        drop(write_guard);
                        drop(_reset.take());
                        if needs_more_content {
                            handle.maybe_start_content_drain(
                                Some(Arc::clone(&notifier_worker)),
                                false,
                            );
                        }
                        notifier_worker(EngineEvent::Ready);
                    }
                    Err(err) => {
                        handle.set_runtime_state(false, Some(format!("Reindex failed: {err}")));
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
            self.set_runtime_state(false, Some("Failed to spawn reindex worker".to_string()));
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
        }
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

        let mut roots = parse_scope_paths(&scope.roots);
        if roots.is_empty() {
            roots = Self::default_scope().roots;
        }
        let allow = parse_scope_paths(&scope.allow);
        let deny = parse_scope_paths(&scope.deny);
        let content_vec = parse_scope_paths(&scope.content_roots);
        let documents = scope.documents || !content_vec.is_empty();
        let content_roots = if content_vec.is_empty() {
            None
        } else {
            Some(content_vec.clone())
        };
        let mut content_filter = self
            .saved_scope()
            .map(|prior| prior.content_filter)
            .unwrap_or_default();
        content_filter.enable_images = scope.enable_images;
        let image_ocr = documents && scope.image_ocr;

        let new_scope = Scope {
            roots,
            allow,
            deny,
            documents,
            content_roots,
            image_ocr,
            content_filter,
            ..Scope::default()
        };

        let handle = self.clone();
        let notifier: Arc<dyn Fn(EngineEvent) + Send + Sync> = Arc::new(on_event);
        std::thread::Builder::new()
            .name("lumen-win-scope-reindex".to_string())
            .spawn(move || {
                let mut _reset = Some(reset);
                let write_guard = handle.write_lock.lock().unwrap_or_else(|e| e.into_inner());
                handle.pause_watcher();
                handle.set_runtime_state(true, Some("Applying index scope...".to_string()));
                notifier(EngineEvent::Updated);

                let same_name_scope = handle.saved_scope().is_some_and(|prior| {
                    prior.roots == new_scope.roots
                        && prior.allow == new_scope.allow
                        && prior.deny == new_scope.deny
                });
                let result: Result<()> = if handle.db_path.exists()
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
                    lumen::scan_with_progress(&handle.db_path, &new_scope, None).map(|_| ())
                };

                let mut needs_more_content = false;
                if result.is_ok() && new_scope.documents && new_scope.content_roots.is_some() {
                    needs_more_content = lumen::index_content(&handle.db_path, 64)
                        .is_ok_and(|batch| batch.pending > 0);
                }

                match result {
                    Ok(()) => {
                        let _ = handle.reload();
                        handle.invalidate_slow_session();
                        handle.set_runtime_state(false, None);
                        let _ = handle.refresh_cached_status();
                        handle.resume_watcher();
                        drop(write_guard);
                        drop(_reset.take());
                        if needs_more_content {
                            handle.maybe_start_content_drain(Some(Arc::clone(&notifier)), false);
                        }
                        notifier(EngineEvent::Ready);
                    }
                    Err(err) => {
                        handle
                            .set_runtime_state(false, Some(format!("Scope update failed: {err}")));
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
                handle.set_runtime_state(
                    true,
                    Some(format!("Indexing volume {}...", root.display())),
                );
                notifier_worker(EngineEvent::Updated);
                match lumen::index_volume(&handle.db_path, &root, None, None) {
                    Ok(_) => {
                        let _ = handle.reload();
                        handle.set_runtime_state(false, None);
                        let _ = handle.refresh_cached_status();
                        notifier_worker(EngineEvent::Ready);
                    }
                    Err(err) => {
                        handle
                            .set_runtime_state(false, Some(format!("Volume index failed: {err}")));
                        let _ = handle.refresh_cached_status();
                        notifier_worker(EngineEvent::ReindexFailed);
                    }
                }
            })
            .is_err()
        {
            self.set_runtime_state(
                false,
                Some("Failed to spawn volume index worker".to_string()),
            );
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

    fn set_runtime_state(&self, indexing: bool, message: Option<String>) {
        if let Ok(mut st) = self.state.lock() {
            st.indexing = indexing;
            st.message = message.clone();
        }
        if let Ok(mut cached) = self.cached_status_view.lock()
            && let Some(ref mut view) = *cached
        {
            view.indexing = indexing;
            view.message = if view.ready {
                message
            } else {
                message.or_else(|| Some("Index not built yet".to_string()))
            };
        }
    }

    pub fn search(&self, query: &str, mode: Mode, limit: usize) -> Result<Vec<Hit>> {
        let mut guard = self
            .session
            .lock()
            .map_err(|_| anyhow::anyhow!("search session lock poisoned"))?;
        let Some(session) = guard.as_mut() else {
            return Ok(Vec::new());
        };
        session.search(query, mode, limit)
    }

    /// Runs `Mode::Text` / SQLite lexical search on a dedicated read-only `SearchSession`
    /// opened without `NameFast` (`open_with_names(..., false)`), so background Lane 2 queries
    /// never contend on `self.session` locked by Lane 1 keystrokes.
    pub fn search_lane_slow(&self, query: &str, mode: Mode, limit: usize) -> Result<Vec<Hit>> {
        if !self.db_path.exists() {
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
        let semantic_chunks = lumen::open_read(&self.db_path)
            .ok()
            .and_then(|conn| lumen::gemma_coverage(&conn).ok())
            .map(|cov| u64::try_from(cov.embedded_chunks.max(0)).unwrap_or(0))
            .unwrap_or(0);
        let image_vectors = lumen::image_status(&self.db_path)
            .ok()
            .and_then(|st| serde_json::to_value(st).ok())
            .and_then(|val| val.get("vectors").and_then(|v| v.as_u64()))
            .unwrap_or(0);
        (semantic_chunks, image_vectors)
    }

    /// Returns `true` when the local Gemma model, projector, runtime, and indexed image vectors are ready.
    pub fn image_search_ready(&self) -> bool {
        if !self.db_path.exists() {
            return false;
        }
        let (_, image_vectors) = self.gemma_coverage_counts();
        if image_vectors == 0 {
            return false;
        }
        lumen::GemmaModel::installed(Some(&crate::paths::gemma_home())).is_ok_and(|model| {
            let st = model.install_status();
            st.has_model && st.has_projector && st.has_runtime
        })
    }

    /// Returns `true` when text semantic search is indexed and model assets are present.
    pub fn is_gemma_semantic_searchable(&self) -> bool {
        if !self.db_path.exists() {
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

    /// Lazily opens `GemmaSearchSession` in memory if assets and embeddings exist.
    pub fn warm_gemma_session(&self) -> Result<bool> {
        if !self.db_path.exists() {
            return Ok(false);
        }
        let mut guard = self
            .gemma_session
            .lock()
            .map_err(|_| anyhow::anyhow!("gemma session lock poisoned"))?;
        if guard.is_some() {
            self.mark_gemma_used();
            return Ok(true);
        }
        let model = lumen::GemmaModel::installed(Some(&crate::paths::gemma_home()))?;
        let st = model.install_status();
        if !st.has_model || !st.has_runtime {
            return Ok(false);
        }
        let has_text = lumen::open_read(&self.db_path)
            .ok()
            .and_then(|conn| lumen::gemma_coverage(&conn).ok())
            .is_some_and(|cov| cov.searchable());
        let has_images = st.has_projector && self.gemma_coverage_counts().1 > 0;
        if !has_text && !has_images {
            return Ok(false);
        }
        let session = GemmaSearchSession::open(&self.db_path, &model)?;
        *guard = Some(session);
        self.mark_gemma_used();
        Ok(true)
    }

    /// Runs semantic text search ONLY if `GemmaSearchSession` is already warm in memory (never cold-starts on keystrokes).
    pub fn try_search_semantic_cached(&self, query: &str, limit: usize) -> Option<Vec<Hit>> {
        let trimmed = query.trim();
        if !self.db_path.exists() || trimmed.is_empty() || !lumen::query_allows_semantic(trimmed) {
            return None;
        }
        let mut guard = self.gemma_session.try_lock().ok()?;
        let session = guard.as_mut()?;
        match session.search(trimmed, limit) {
            Ok(hits) => {
                self.mark_gemma_used();
                Some(hits)
            }
            Err(_) => {
                *guard = None;
                self.clear_gemma_used();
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
        if crate::settings::normalize_embedding_backend(backend) != "local_openai" {
            return self.try_search_semantic_cached(query, limit);
        }
        let trimmed = query.trim();
        let trimmed_model = local_model.trim();
        if !self.db_path.exists()
            || trimmed.is_empty()
            || trimmed_model.is_empty()
            || !lumen::query_allows_semantic(trimmed)
            || lumen::validate_loopback_url(local_url).is_err()
        {
            return None;
        }
        let cfg = LocalOpenAiConfig {
            url: local_url.trim().to_string(),
            model: trimmed_model.to_string(),
        };
        let mut guard = self.local_openai_session.try_lock().ok()?;
        let (cached_cfg, session) = guard.as_mut()?;
        if *cached_cfg != cfg {
            return None;
        }
        match session.search(trimmed, limit) {
            Ok(hits) => Some(hits),
            Err(_) => {
                *guard = None;
                None
            }
        }
    }

    /// Runs `img <query>` image search ONLY if `GemmaSearchSession` is already warm in memory.
    /// Returns `None` without blocking when cold or warming so keystroke handlers never stall the UI thread.
    pub fn try_search_images_cached(&self, query: &str, limit: usize) -> Option<Result<Vec<Hit>>> {
        let trimmed = query.trim();
        if !self.db_path.exists() || trimmed.is_empty() || !lumen::query_allows_semantic(trimmed) {
            return Some(Ok(Vec::new()));
        }
        let mut guard = self.gemma_session.try_lock().ok()?;
        let session = guard.as_mut()?;
        let res = session.search_images(trimmed, limit);
        if res.is_err() {
            *guard = None;
            self.clear_gemma_used();
        } else {
            self.mark_gemma_used();
        }
        Some(res)
    }

    /// Lazily opens `GemmaSearchSession` when `img <query>` is invoked and queries indexed image vectors.
    pub fn search_images(&self, query: &str, limit: usize) -> Result<Vec<Hit>> {
        let trimmed = query.trim();
        if !self.db_path.exists() || trimmed.is_empty() || !lumen::query_allows_semantic(trimmed) {
            return Ok(Vec::new());
        }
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
            let (_, image_vectors) = self.gemma_coverage_counts();
            if image_vectors == 0 {
                return Ok(Vec::new());
            }
            let session = GemmaSearchSession::open(&self.db_path, &model)?;
            *guard = Some(session);
        }
        let session = guard.as_mut().expect("gemma session initialized");
        let res = session.search_images(trimmed, limit);
        if res.is_err() {
            *guard = None;
            self.clear_gemma_used();
        } else {
            self.mark_gemma_used();
        }
        res
    }

    /// Lazily opens `GemmaSearchSession` when semantic text search is enabled and indexed.
    pub fn search_semantic(&self, query: &str, limit: usize) -> Result<Vec<Hit>> {
        let trimmed = query.trim();
        if !self.db_path.exists() || trimmed.is_empty() || !lumen::query_allows_semantic(trimmed) {
            return Ok(Vec::new());
        }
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
            let session = GemmaSearchSession::open(&self.db_path, &model)?;
            *guard = Some(session);
        }
        let session = guard.as_mut().expect("gemma session initialized");
        let res = session.search(trimmed, limit);
        if res.is_err() {
            *guard = None;
            self.clear_gemma_used();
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
        if crate::settings::normalize_embedding_backend(backend) != "local_openai" {
            return self.search_semantic(query, limit);
        }
        let trimmed = query.trim();
        if trimmed.is_empty() || !lumen::query_allows_semantic(trimmed) {
            return Ok(Vec::new());
        }
        lumen::validate_loopback_url(local_url)?;
        let trimmed_model = local_model.trim();
        anyhow::ensure!(
            !trimmed_model.is_empty(),
            "local OpenAI embedding model must not be empty"
        );
        if !self.db_path.exists() || self.local_openai_coverage_count(local_url, trimmed_model) == 0
        {
            return Ok(Vec::new());
        }
        let cfg = LocalOpenAiConfig {
            url: local_url.trim().to_string(),
            model: trimmed_model.to_string(),
        };
        let mut guard = self
            .local_openai_session
            .lock()
            .map_err(|_| anyhow::anyhow!("local OpenAI session lock poisoned"))?;
        let needs_open = guard
            .as_ref()
            .is_none_or(|(cached_cfg, _)| *cached_cfg != cfg);
        if needs_open {
            let session = SemanticSearchSession::open_local_openai(&self.db_path, &cfg, None)?;
            *guard = Some((cfg, session));
        }
        let (_, session) = guard.as_mut().expect("local OpenAI session initialized");
        let res = session.search(trimmed, limit);
        if res.is_err() {
            *guard = None;
        }
        res
    }

    /// Reads stored Local OpenAI text chunk coverage from SQLite without probing the network.
    pub fn local_openai_coverage_count(&self, url: &str, model: &str) -> u64 {
        if !self.db_path.exists() {
            return 0;
        }
        let trimmed_model = model.trim();
        if trimmed_model.is_empty()
            || lumen::validate_loopback_url(url).is_err()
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
        if crate::settings::normalize_embedding_backend(backend) != "local_openai" {
            return self.run_gemma_index_now();
        }
        anyhow::ensure!(
            self.db_path.exists(),
            "Index database has not been created yet"
        );
        lumen::validate_loopback_url(local_url)?;
        let trimmed_model = local_model.trim();
        anyhow::ensure!(
            !trimmed_model.is_empty(),
            "Local OpenAI embedding model must not be empty"
        );
        let cfg = LocalOpenAiConfig {
            url: local_url.trim().to_string(),
            model: trimmed_model.to_string(),
        };

        let saved_scope = self.saved_scope();
        if saved_scope
            .as_ref()
            .is_some_and(|s| s.documents && s.content_roots.is_some())
        {
            let stop = AtomicBool::new(false);
            let _ = lumen::ContentBatch::stream(&self.db_path, 64, &stop, |batch| {
                if batch.pending == 0 || (batch.processed == 0 && batch.skipped == 0) {
                    stop.store(true, Ordering::Release);
                }
                Ok(())
            });
        }

        let docs_enabled = lumen::open_read(&self.db_path)
            .and_then(|conn| lumen::gemma_coverage(&conn))
            .is_ok_and(|cov| cov.documents_enabled);
        anyhow::ensure!(
            docs_enabled,
            "Enable Document Indexing and select at least one content folder in Index settings first"
        );

        let mut semantic_indexed = 0usize;
        let stop = AtomicBool::new(false);
        let mut batches = 0usize;
        lumen::EmbedBatch::stream(
            &self.db_path,
            lumen::ModelBackend::LocalOpenAi(&cfg),
            64,
            &stop,
            |batch| {
                semantic_indexed = semantic_indexed.saturating_add(batch.new_embeddings);
                batches += 1;
                if batches >= 64 || !batch.has_more {
                    stop.store(true, Ordering::Release);
                }
                Ok(())
            },
        )?;

        if semantic_indexed > 0
            && let Ok(mut guard) = self.local_openai_session.lock()
        {
            *guard = None;
        }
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
        let model = lumen::GemmaModel::installed(Some(&crate::paths::gemma_home()))?;
        model.inspect(false)?;

        let saved_scope = self.saved_scope();
        if saved_scope
            .as_ref()
            .is_some_and(|s| s.documents && s.content_roots.is_some())
        {
            let stop = AtomicBool::new(false);
            let _ = lumen::ContentBatch::stream(&self.db_path, 64, &stop, |batch| {
                if batch.pending == 0 || (batch.processed == 0 && batch.skipped == 0) {
                    stop.store(true, Ordering::Release);
                }
                Ok(())
            });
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
            let mut batches = 0usize;
            lumen::EmbedBatch::stream(
                &self.db_path,
                lumen::ModelBackend::Gemma(&model),
                64,
                &stop,
                |batch| {
                    semantic_indexed = semantic_indexed.saturating_add(batch.new_embeddings);
                    batches += 1;
                    if batches >= 64 || !batch.has_more {
                        stop.store(true, Ordering::Release);
                    }
                    Ok(())
                },
            )?;
        }

        let mut images_indexed = 0usize;
        if status.has_projector && has_image_scope {
            let projector = model.home().join("mmproj-embeddinggemma-2-Q8_0.gguf");
            let stop = AtomicBool::new(false);
            let mut batches = 0usize;
            lumen::ImageSearchSession::index_stream(
                &self.db_path,
                &model,
                &projector,
                None,
                16,
                &stop,
                |batch| {
                    images_indexed = images_indexed.saturating_add(batch.indexed);
                    batches += 1;
                    if batches >= 64 || batch.limited || batch.next_after.is_none() {
                        stop.store(true, Ordering::Release);
                    }
                    Ok(())
                },
            )?;
        }

        let _ = self.reload();
        let _ = self.refresh_cached_status();
        Ok((semantic_indexed, images_indexed))
    }

    fn build_status_from_session(
        session: Option<&SearchSession>,
        indexing: bool,
        runtime_message: Option<String>,
    ) -> IndexStatusView {
        match session {
            Some(session) => match session.status(false) {
                Ok(value) => {
                    let total_items = value.get("items").and_then(|v| v.as_u64()).unwrap_or(0);
                    IndexStatusView {
                        ready: true,
                        indexing,
                        total_items,
                        message: runtime_message,
                    }
                }
                Err(err) => IndexStatusView {
                    ready: false,
                    indexing,
                    total_items: 0,
                    message: Some(err.to_string()),
                },
            },
            None => IndexStatusView {
                ready: false,
                indexing,
                total_items: 0,
                message: runtime_message.or_else(|| Some("Index not built yet".to_string())),
            },
        }
    }

    /// Returns the cached `IndexStatusView` without running SQLite aggregation queries on keystrokes.
    /// Populates the cache once if never populated yet.
    pub fn cached_status(&self) -> IndexStatusView {
        if let Ok(cached) = self.cached_status_view.lock()
            && let Some(view) = cached.as_ref()
        {
            return view.clone();
        }
        self.refresh_cached_status()
    }

    /// Queries SQLite once cleanly, updates the cached `IndexStatusView`, and returns it.
    pub fn refresh_cached_status(&self) -> IndexStatusView {
        let (indexing, runtime_message) = match self.state.lock() {
            Ok(st) => (st.indexing, st.message.clone()),
            Err(_) => (false, None),
        };

        let view = match self.session.lock() {
            Ok(guard) => {
                if let Some(session) = guard.as_ref() {
                    Self::build_status_from_session(Some(session), indexing, runtime_message)
                } else if self.db_path.exists() {
                    match SearchSession::open_with_names(&self.db_path, false) {
                        Ok(session) => Self::build_status_from_session(
                            Some(&session),
                            indexing,
                            runtime_message,
                        ),
                        Err(err) => IndexStatusView {
                            ready: false,
                            indexing,
                            total_items: 0,
                            message: Some(err.to_string()),
                        },
                    }
                } else {
                    Self::build_status_from_session(None, indexing, runtime_message)
                }
            }
            Err(_) => IndexStatusView {
                ready: false,
                indexing,
                total_items: 0,
                message: Some("Search session unavailable".to_string()),
            },
        };

        if let Ok(mut cached) = self.cached_status_view.lock() {
            *cached = Some(view.clone());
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
        if trimmed.is_empty() || !self.db_path.exists() {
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
}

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
    let trimmed_model = model.trim();
    if trimmed_model.is_empty() {
        return Err("Local OpenAI embedding model must not be empty".to_string());
    }
    lumen::validate_loopback_url(url).map_err(|e| format!("{e:#}"))?;
    let cfg = LocalOpenAiConfig {
        url: url.trim().to_string(),
        model: trimmed_model.to_string(),
    };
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
        let drain_thread = engine.content_drain.lock().unwrap().thread.take();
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

        stop_server.store(true, Ordering::Release);
        let _ = server.join();
    }
}
