//! In-process handle to `lumen`'s persistent `SearchSession` and index status.

use crate::protocol::IndexStatusView;
use anyhow::Result;
use lumen::{Hit, Mode, SearchSession, standard_database};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Persistent in-process search session handle backed by `lumen`.
#[derive(Clone)]
pub struct EngineHandle {
    db_path: PathBuf,
    session: Arc<Mutex<Option<SearchSession>>>,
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
        })
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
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
        let guard = match self.session.lock() {
            Ok(guard) => guard,
            Err(_) => {
                return IndexStatusView {
                    ready: false,
                    indexing: false,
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
                        indexing: false,
                        total_items,
                        message: None,
                    }
                }
                Err(err) => IndexStatusView {
                    ready: false,
                    indexing: false,
                    total_items: 0,
                    message: Some(err.to_string()),
                },
            },
            None => IndexStatusView {
                ready: false,
                indexing: false,
                total_items: 0,
                message: Some("Index not built yet".to_string()),
            },
        }
    }
}
