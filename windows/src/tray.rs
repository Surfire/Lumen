//! System tray icon lifecycle and context menu controller.

/// Controller for the Windows notification-area tray icon and menu.
#[derive(Debug, Default)]
pub struct TrayController;

impl TrayController {
    pub fn new() -> Self {
        Self
    }
}
