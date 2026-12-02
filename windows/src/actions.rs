//! Result activation, context action menus, and system/shell execution handlers.

use crate::protocol::{ContextActionItem, DefaultFileAction, ResultRow};
use anyhow::Result;

/// Outcome returned to the host shell after running an action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActionOutcome {
    NoOp,
    DismissPanel,
    Toast { message: String, is_error: bool },
    PushFolderScope { path: String, name: String },
    OpenInlinePreview { path: String },
}

/// Builds context menu actions available for `row`.
pub fn build_context_actions(
    row: &ResultRow,
    default_file_action: DefaultFileAction,
) -> Vec<ContextActionItem> {
    let _ = (row, default_file_action);
    Vec::new()
}

/// Executes a named action against a result target path or identifier.
pub fn execute_action(action_id: &str, path: &str) -> Result<ActionOutcome> {
    let _ = (action_id, path);
    Ok(ActionOutcome::NoOp)
}
