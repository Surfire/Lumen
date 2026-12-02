//! In-process handle to `lumen`'s persistent `SearchSession` and background indexer.

use crate::protocol::{ExternalVolumeView, FileDiagnosisView, IndexScopeView, IndexStatusView};
use anyhow::Result;
use lumen::{
    DiagnoseReason, GemmaSearchSession, Hit, Mode, ScanStats, Scope, SearchSession, scan,
    standard_database,
};
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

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

/// Persistent in-process search session handle backed by `lumen`.
#[derive(Clone)]
pub struct EngineHandle {
    db_path: PathBuf,
    session: Arc<Mutex<Option<SearchSession>>>,
    gemma_session: Arc<Mutex<Option<GemmaSearchSession>>>,
    state: Arc<Mutex<EngineRuntimeState>>,
    reindexing: Arc<AtomicBool>,
}

impl EngineHandle {
    pub fn open_default() -> Result<Self> {
        Self::open(&standard_database())
    }

    pub fn open(db_path: &Path) -> Result<Self> {
        let session = if db_path.exists() {
            Some(SearchSession::open(db_path)?)
        } else {
            None
        };
        Ok(Self {
            db_path: db_path.to_path_buf(),
            session: Arc::new(Mutex::new(session)),
            gemma_session: Arc::new(Mutex::new(None)),
            state: Arc::new(Mutex::new(EngineRuntimeState::default())),
            reindexing: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    /// Reopens the read-only `SearchSession` against `db_path` if the database file exists.
    pub fn reload(&self) -> Result<bool> {
        if !self.db_path.exists() {
            return Ok(false);
        }
        let fresh = SearchSession::open(&self.db_path)?;
        let mut guard = self
            .session
            .lock()
            .map_err(|_| anyhow::anyhow!("search session lock poisoned"))?;
        *guard = Some(fresh);
        if let Ok(mut gemma_guard) = self.gemma_session.lock() {
            *gemma_guard = None;
        }
        Ok(true)
    }

    /// Synchronously scans `root` into this handle's database and reloads the session.
    pub fn index_directory(&self, root: &Path, documents: bool) -> Result<ScanStats> {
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
        let stats = scan(&self.db_path, &scope)?;
        let _ = self.reload()?;
        if let Ok(mut st) = self.state.lock() {
            st.indexing = false;
            st.message = None;
        }
        Ok(stats)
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

        #[cfg(windows)]
        {
            let handle = self.clone();
            let notifier = Arc::new(on_event);
            let _ = std::thread::Builder::new()
                .name("lumen-win-engine-watch".to_string())
                .spawn(move || {
                    handle.run_windows_watch_loop(notifier);
                });
        }

        #[cfg(not(windows))]
        {
            let _ = on_event;
        }
    }

    #[cfg(windows)]
    fn run_windows_watch_loop(&self, notifier: Arc<dyn Fn(EngineEvent) + Send + Sync>) {
        if let Some(parent) = self.db_path.parent()
            && !parent.as_os_str().is_empty()
            && let Err(err) = fs::create_dir_all(parent)
        {
            self.set_runtime_state(
                false,
                Some(format!("Failed to prepare index directory: {err}")),
            );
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
                    notifier(EngineEvent::Ready);
                }
                Err(err) => {
                    self.set_runtime_state(false, Some(format!("Initial scan failed: {err}")));
                    notifier(EngineEvent::ReindexFailed);
                }
            }
        }

        let watch_scope = if self.db_path.exists() {
            Scope::default()
        } else {
            Self::default_scope()
        };

        let result =
            lumen::watch_with_launch_progress(&self.db_path, &watch_scope, None, true, |event| {
                match event {
                    lumen::WatchEvent::Cached => {
                        let needs_load = self
                            .session
                            .lock()
                            .map(|guard| guard.is_none())
                            .unwrap_or(false);
                        if needs_load {
                            let _ = self.reload();
                        }
                        notifier(EngineEvent::Updated);
                    }
                    lumen::WatchEvent::Ready => {
                        let _ = self.reload();
                        self.set_runtime_state(false, None);
                        notifier(EngineEvent::Ready);
                    }
                    lumen::WatchEvent::Updated => {
                        let _ = self.reload();
                        self.set_runtime_state(false, None);
                        notifier(EngineEvent::Updated);
                    }
                }
                Ok(())
            });

        if let Err(err) = result {
            self.set_runtime_state(false, Some(format!("Background watcher stopped: {err}")));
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
        let notifier = Arc::new(on_event);
        let notifier_worker = Arc::clone(&notifier);

        if std::thread::Builder::new()
            .name("lumen-win-reindex".to_string())
            .spawn(move || {
                let _guard = reset;
                handle.set_runtime_state(true, Some("Reindexing...".to_string()));
                notifier_worker(EngineEvent::Updated);

                if let Some(parent) = handle.db_path.parent()
                    && !parent.as_os_str().is_empty()
                    && let Err(err) = fs::create_dir_all(parent)
                {
                    handle.set_runtime_state(false, Some(format!("Reindex failed: {err}")));
                    notifier_worker(EngineEvent::ReindexFailed);
                    return;
                }

                let scope = handle.saved_scope().unwrap_or_else(Self::default_scope);

                match scan(&handle.db_path, &scope) {
                    Ok(_) => {
                        let _ = handle.reload();
                        handle.set_runtime_state(false, None);
                        notifier_worker(EngineEvent::Ready);
                    }
                    Err(err) => {
                        handle.set_runtime_state(false, Some(format!("Reindex failed: {err}")));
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
        let notifier = Arc::new(on_event);
        std::thread::Builder::new()
            .name("lumen-win-scope-reindex".to_string())
            .spawn(move || {
                let _guard = reset;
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

                if result.is_ok() && new_scope.documents && new_scope.content_roots.is_some() {
                    let stop = AtomicBool::new(false);
                    let mut batches = 0usize;
                    let _ = lumen::ContentBatch::stream(&handle.db_path, 64, &stop, |batch| {
                        batches += 1;
                        if batches >= 8
                            || batch.pending == 0
                            || (batch.processed == 0 && batch.skipped == 0)
                        {
                            stop.store(true, Ordering::Release);
                        }
                        Ok(())
                    });
                }

                match result {
                    Ok(()) => {
                        let _ = handle.reload();
                        handle.set_runtime_state(false, None);
                        notifier(EngineEvent::Ready);
                    }
                    Err(err) => {
                        handle
                            .set_runtime_state(false, Some(format!("Scope update failed: {err}")));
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
                        notifier_worker(EngineEvent::Ready);
                    }
                    Err(err) => {
                        handle
                            .set_runtime_state(false, Some(format!("Volume index failed: {err}")));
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
            st.message = message;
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
        lumen::GemmaModel::installed(None).is_ok_and(|model| {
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
        lumen::GemmaModel::installed(None).is_ok_and(|model| {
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
            return Ok(true);
        }
        let model = lumen::GemmaModel::installed(None)?;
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
            let model = lumen::GemmaModel::installed(None)?;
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
            let model = lumen::GemmaModel::installed(None)?;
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
        }
        res
    }

    /// Verifies local Gemma 2 assets and drains pending text semantic & image embedding batches.
    pub fn run_gemma_index_now(&self) -> Result<(usize, usize)> {
        anyhow::ensure!(
            self.db_path.exists(),
            "Index database has not been created yet"
        );
        let model = lumen::GemmaModel::installed(None)?;
        model.inspect(false)?;

        let saved_scope = self.saved_scope();
        if saved_scope
            .as_ref()
            .is_some_and(|s| s.documents && s.content_roots.is_some())
        {
            let stop = AtomicBool::new(false);
            let mut batches = 0usize;
            let _ = lumen::ContentBatch::stream(&self.db_path, 64, &stop, |batch| {
                batches += 1;
                if batches >= 8
                    || batch.pending == 0
                    || (batch.processed == 0 && batch.skipped == 0)
                {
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
                    if batches >= 64
                        || !batch.has_more
                        || (batch.new_embeddings == 0 && batch.skipped_chunks == 0)
                    {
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
        Ok((semantic_indexed, images_indexed))
    }

    pub fn status(&self) -> IndexStatusView {
        let (indexing, runtime_message) = match self.state.lock() {
            Ok(st) => (st.indexing, st.message.clone()),
            Err(_) => (false, None),
        };

        let guard = match self.session.lock() {
            Ok(guard) => guard,
            Err(_) => {
                return IndexStatusView {
                    ready: false,
                    indexing,
                    total_items: 0,
                    message: Some("Search session unavailable".to_string()),
                };
            }
        };

        match guard.as_ref() {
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
}
