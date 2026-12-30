//! Foundational Windows desktop utilities and shared DTOs for `lumen-win`.

pub mod browser_tabs;
pub mod dictionary;
pub mod feedback_hud;
#[cfg(any(windows, test))]
pub mod file_manager;
pub mod frecency;
pub mod i18n;
pub mod paths;
pub mod security;
pub mod shared;
pub mod window_mgmt;
