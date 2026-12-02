//! In-process handle to `lumen`'s persistent `SearchSession` and background indexer.

use crate::protocol::IndexStatusView;
use anyhow::Result;
use lumen::{Hit, Mode, ScanStats, Scope, SearchSession, scan, standard_database};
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
}
