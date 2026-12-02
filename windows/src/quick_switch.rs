//! Quick Switch bridge for native Windows Open/Save file dialogs.

use anyhow::Result;
use std::path::Path;

/// Kind of active native Windows Open/Save file dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogKind {
    Open,
    Save,
}

/// Snapshot of an active native file dialog detected before Lumen opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogContext {
    pub hwnd: isize,
    pub process_id: u32,
    pub app_name: String,
    pub kind: DialogKind,
}

/// Outcome of attempting to switch a native file dialog's location.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SwitchOutcome {
    Switched,
    NoActiveDialog,
    Unsupported(String),
}

/// Narrow adapter over Win32 / UI Automation / COM file dialog controls.
pub trait DialogAdapter {
    fn active_dialog(&self) -> Option<DialogContext>;
    fn switch_folder(&self, dialog: &DialogContext, folder: &Path) -> Result<SwitchOutcome>;
    fn select_file(&self, dialog: &DialogContext, file: &Path) -> Result<SwitchOutcome>;
}

/// Executes Quick Switch for the selected folder or file in the active dialog.
pub fn execute_quick_switch(
    adapter: &dyn DialogAdapter,
    dialog: &DialogContext,
    target: &Path,
    is_dir: bool,
) -> Result<SwitchOutcome> {
    if is_dir {
        adapter.switch_folder(dialog, target)
    } else {
        adapter.select_file(dialog, target)
    }
}
