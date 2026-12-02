//! Unified search query orchestration across calculator, apps, actions, and files.

use crate::apps::AppCatalog;
use crate::engine::EngineHandle;
use crate::protocol::{ResultRow, ScopeBreadcrumb};
use crate::settings::WinSettings;

/// Current query text, folder scope breadcrumbs, and optional explicit search mode.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QueryState {
    pub query: String,
    pub scope_stack: Vec<ScopeBreadcrumb>,
    pub mode: Option<String>,
}

/// Evaluates `state` against the engine, app catalog, and settings to produce ranked `ResultRow`s.
pub fn evaluate_search(
    state: &QueryState,
    engine: &EngineHandle,
    apps: &AppCatalog,
    settings: &WinSettings,
) -> Vec<ResultRow> {
    let _ = (state, engine, apps, settings);
    Vec::new()
}
