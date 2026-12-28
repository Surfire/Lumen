//! Single-source-of-truth cross-platform launcher domain engines for Lumen.
//!
//! Zero UI dependencies, serde-ready, preserving formal invariants
//! `INV-71`, `INV-72`, `INV-73`, `INV-74`, and `INV-75`.

pub mod ai_tools;
pub mod bookmarks;
pub mod browser_tabs;
pub mod calc;
pub mod clipboard_policy;
pub mod clipboard_search;
pub mod crypto;
pub mod diagnostics;
pub mod double_tap;
pub mod frecency;
pub mod keybindings;
pub mod panel_layout;
pub mod search_fusion;
pub mod settings_catalog;
pub mod snippets;
pub mod translation_prompt;
pub mod update_envelope;
pub mod window_layout;

pub use search_fusion::SearchSort;
