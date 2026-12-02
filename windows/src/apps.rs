//! Installed Windows application discovery and matching catalog.

use std::path::PathBuf;

/// Discovered Windows application or Start Menu shortcut entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    pub launch_path: PathBuf,
    pub subtitle: String,
    pub keywords: Vec<String>,
}

/// In-memory catalog of installed desktop and packaged applications.
#[derive(Clone, Debug, Default)]
pub struct AppCatalog {
    entries: Vec<AppEntry>,
}

impl AppCatalog {
    pub fn new(entries: Vec<AppEntry>) -> Self {
        Self { entries }
    }

    pub fn discover() -> Self {
        Self::default()
    }

    pub fn entries(&self) -> &[AppEntry] {
        &self.entries
    }

    pub fn search(&self, query: &str, limit: usize) -> Vec<&AppEntry> {
        let _ = (query, limit);
        Vec::new()
    }
}
