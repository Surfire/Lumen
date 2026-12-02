//! Typed JSON message contract and panel sizing geometry shared between the
//! Win32 host and the WebView2 frontend.

use serde::{Deserialize, Serialize};

/// Primary Enter behavior when activating a file search result.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultFileAction {
    #[default]
    Open,
    Reveal,
}

/// Active directory scope crumb shown above or inside the search bar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopeBreadcrumb {
    pub path: String,
    pub name: String,
}

/// Messages sent from the WebView2 UI to the native Rust host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UiToHost {
    Ready,
    QueryChanged {
        query: String,
        #[serde(default)]
        scope_stack: Vec<ScopeBreadcrumb>,
        #[serde(default)]
        mode: Option<String>,
    },
    MoveSelection {
        delta: i32,
    },
    Activate {
        index: usize,
        #[serde(default)]
        alternate: bool,
    },
    ToggleContextMenu,
    RunContextAction {
        action_id: String,
        path: String,
    },
    PushFolderScope {
        path: String,
        name: String,
    },
    PopFolderScope,
    ToggleInlinePreview,
    OpenFloatingPreview,
    CloseFloatingPreview,
    ClosePanel,
    QuickSwitchSelect {
        path: String,
        is_dir: bool,
    },
    QuickSwitchDismiss,
    SetDefaultFileAction {
        action: DefaultFileAction,
    },
    SetFolderAlias {
        alias: String,
        path: String,
    },
    RemoveFolderAlias {
        alias: String,
    },
    SetHotKey {
        modifiers: u32,
        vk: u32,
    },
    ImeComposition {
        active: bool,
    },
    PreviewSheetSelect {
        index: usize,
    },
}

/// Messages pushed from the native Rust host to the WebView2 UI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostToUi {
    StateUpdate {
        query: String,
        scope_stack: Vec<ScopeBreadcrumb>,
        results: Vec<ResultRow>,
        selected_index: usize,
        panel_mode: String,
        overlay: OverlayState,
        file_dialog_banner: Option<FileDialogBanner>,
        quick_switch_folders: Vec<QuickSwitchFolder>,
        hotkey_status: HotKeyStatusView,
        default_file_action: DefaultFileAction,
        dark_mode: bool,
        locale: String,
        index_status: IndexStatusView,
    },
    InlinePreviewUpdate {
        state: PreviewUiState,
    },
    ContextMenuUpdate {
        open: bool,
        items: Vec<ContextActionItem>,
    },
    Toast {
        message: String,
        is_error: bool,
    },
}

/// Discriminator for a row displayed in the launcher result list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResultKind {
    File,
    App,
    Calculation,
    WebQuicklink,
    SystemAction,
    QuickSwitchFolder,
}

/// Unified result row serialized from the Rust search pipeline to the UI.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultRow {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub path: Option<String>,
    pub kind: ResultKind,
    pub availability: Option<String>,
    pub category_badge: Option<String>,
    pub icon_data_uri: Option<String>,
    pub symbol: Option<String>,
    pub snippet: Option<String>,
    pub has_preview: bool,
    #[serde(default)]
    pub highlight_ranges: Vec<(usize, usize)>,
}

/// Active secondary overlay rendered over or alongside the results list.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OverlayState {
    #[default]
    None,
    ContextMenu {
        count: usize,
    },
    InlinePreview {
        path: String,
    },
}

/// Banner indicating an active native Open/Save dialog ready for Quick Switch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileDialogBanner {
    pub app_name: String,
    /// `"open"` or `"save"`.
    pub kind: String,
}

/// Candidate folder surfaced in Quick Switch mode.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickSwitchFolder {
    pub path: String,
    pub name: String,
    pub pinned: bool,
}

/// Display status of the global launcher shortcut registration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotKeyStatusView {
    pub active: bool,
    pub shortcut: String,
    pub conflict: Option<String>,
}

/// Summary of local catalog readiness and indexing state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexStatusView {
    pub ready: bool,
    pub indexing: bool,
    pub total_items: u64,
    pub message: Option<String>,
}

/// Lifecycle state for the inline or floating local document preview pane.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PreviewUiState {
    #[default]
    Hidden,
    Loading {
        path: String,
    },
    Ready(PreviewPayload),
    Placeholder {
        name: String,
        path: String,
        provider: String,
    },
    Unavailable {
        path: String,
        reason: String,
    },
}

/// Rendered preview package metadata served over the isolated virtual origin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewPayload {
    pub path: String,
    pub title: String,
    pub format: String,
    pub token: String,
    pub url: String,
    pub csp_nonce: String,
    pub viewport_height: i32,
    pub match_count: usize,
    #[serde(default)]
    pub sheet_names: Vec<String>,
    #[serde(default)]
    pub active_sheet: usize,
}

/// Entry shown in the keyboard-accessible context action menu (`Ctrl+K` / `Alt+Enter`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextActionItem {
    pub id: String,
    pub label: String,
    pub shortcut: Option<String>,
    pub destructive: bool,
}

/// Fixed DPI-independent pixel geometry constants matching Lumen's launcher layout.
pub struct PanelGeometry;

impl PanelGeometry {
    pub const DEFAULT_WIDTH: i32 = 680;
    pub const PREVIEW_WIDTH: i32 = 860;
    pub const HEADER_HEIGHT: i32 = 56;
    pub const FOOTER_HEIGHT: i32 = 28;
    pub const MAX_VISIBLE_ROWS: usize = 8;
    pub const ROW_HEIGHT: i32 = 44;
    pub const PREVIEW_ROW_HEIGHT: i32 = 60;
    pub const EMPTY_HEIGHT: i32 = 56;
    pub const INLINE_PREVIEW_MIN_HEIGHT: i32 = 420;
    pub const BANNER_HEIGHT: i32 = 34;

    /// Returns the expected logical height for a single result row.
    pub fn row_height(row: &ResultRow) -> i32 {
        if row.has_preview {
            Self::PREVIEW_ROW_HEIGHT
        } else {
            Self::ROW_HEIGHT
        }
    }

    /// Computes logical `(width, height)` for the launcher window from the visible rows and overlay.
    pub fn compute_size(
        visible_rows: &[ResultRow],
        overlay: &OverlayState,
        has_banner: bool,
        empty_query: bool,
    ) -> (i32, i32) {
        let width = match overlay {
            OverlayState::InlinePreview { .. } => Self::PREVIEW_WIDTH,
            OverlayState::None | OverlayState::ContextMenu { .. } => Self::DEFAULT_WIDTH,
        };

        let shell = Self::HEADER_HEIGHT
            + Self::FOOTER_HEIGHT
            + if has_banner { Self::BANNER_HEIGHT } else { 0 };

        let body = match overlay {
            OverlayState::ContextMenu { count } => {
                ((*count).min(Self::MAX_VISIBLE_ROWS) as i32) * Self::ROW_HEIGHT
            }
            OverlayState::InlinePreview { .. } => {
                let rows_height: i32 = visible_rows
                    .iter()
                    .take(Self::MAX_VISIBLE_ROWS)
                    .map(Self::row_height)
                    .sum();
                rows_height.max(Self::INLINE_PREVIEW_MIN_HEIGHT)
            }
            OverlayState::None => {
                if visible_rows.is_empty() {
                    if empty_query { 0 } else { Self::EMPTY_HEIGHT }
                } else {
                    visible_rows
                        .iter()
                        .take(Self::MAX_VISIBLE_ROWS)
                        .map(Self::row_height)
                        .sum()
                }
            }
        };

        (width, shell + body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_row(id: &str, kind: ResultKind, has_preview: bool) -> ResultRow {
        ResultRow {
            id: id.to_string(),
            title: "Budget 2026.xlsx".to_string(),
            subtitle: r"C:\Users\alice\Documents".to_string(),
            path: Some(r"C:\Users\alice\Documents\Budget 2026.xlsx".to_string()),
            kind,
            availability: Some("local".to_string()),
            category_badge: Some("XLSX".to_string()),
            icon_data_uri: None,
            symbol: Some("table".to_string()),
            snippet: has_preview.then(|| "Quarterly revenue".to_string()),
            has_preview,
            highlight_ranges: vec![(0, 6)],
        }
    }

    #[test]
    fn ui_to_host_roundtrips_all_variants() {
        let messages = vec![
            UiToHost::Ready,
            UiToHost::QueryChanged {
                query: "budget".to_string(),
                scope_stack: vec![ScopeBreadcrumb {
                    path: r"C:\Users\alice\Documents".to_string(),
                    name: "Documents".to_string(),
                }],
                mode: Some("text".to_string()),
            },
            UiToHost::MoveSelection { delta: -1 },
            UiToHost::Activate {
                index: 2,
                alternate: true,
            },
            UiToHost::ToggleContextMenu,
            UiToHost::RunContextAction {
                action_id: "reveal".to_string(),
                path: r"C:\Users\alice\Documents\Budget 2026.xlsx".to_string(),
            },
            UiToHost::PushFolderScope {
                path: r"C:\Users\alice\Documents".to_string(),
                name: "Documents".to_string(),
            },
            UiToHost::PopFolderScope,
            UiToHost::ToggleInlinePreview,
            UiToHost::OpenFloatingPreview,
            UiToHost::CloseFloatingPreview,
            UiToHost::ClosePanel,
            UiToHost::QuickSwitchSelect {
                path: r"C:\Users\alice\Downloads".to_string(),
                is_dir: true,
            },
            UiToHost::QuickSwitchDismiss,
            UiToHost::SetDefaultFileAction {
                action: DefaultFileAction::Reveal,
            },
            UiToHost::SetFolderAlias {
                alias: "docs".to_string(),
                path: r"C:\Users\alice\Documents".to_string(),
            },
            UiToHost::RemoveFolderAlias {
                alias: "docs".to_string(),
            },
            UiToHost::SetHotKey {
                modifiers: 0x0001,
                vk: 0x20,
            },
            UiToHost::ImeComposition { active: true },
            UiToHost::PreviewSheetSelect { index: 1 },
        ];

        for msg in messages {
            let json = serde_json::to_string(&msg).expect("serialize UiToHost");
            let decoded: UiToHost = serde_json::from_str(&json).expect("deserialize UiToHost");
            assert_eq!(decoded, msg);
        }

        let tagged: UiToHost =
            serde_json::from_str(r#"{"type":"query_changed","query":"abc"}"#).unwrap();
        assert_eq!(
            tagged,
            UiToHost::QueryChanged {
                query: "abc".to_string(),
                scope_stack: Vec::new(),
                mode: None,
            }
        );
    }

    #[test]
    fn host_to_ui_and_preview_states_roundtrip() {
        let rows = vec![
            sample_row("1", ResultKind::File, true),
            sample_row("2", ResultKind::App, false),
            sample_row("3", ResultKind::Calculation, false),
            sample_row("4", ResultKind::WebQuicklink, false),
            sample_row("5", ResultKind::SystemAction, false),
            sample_row("6", ResultKind::QuickSwitchFolder, false),
        ];

        let state_update = HostToUi::StateUpdate {
            query: "budget".to_string(),
            scope_stack: vec![ScopeBreadcrumb {
                path: r"C:\Users\alice".to_string(),
                name: "alice".to_string(),
            }],
            results: rows,
            selected_index: 0,
            panel_mode: "search".to_string(),
            overlay: OverlayState::InlinePreview {
                path: r"C:\Users\alice\Documents\Budget 2026.xlsx".to_string(),
            },
            file_dialog_banner: Some(FileDialogBanner {
                app_name: "Notepad".to_string(),
                kind: "save".to_string(),
            }),
            quick_switch_folders: vec![QuickSwitchFolder {
                path: r"C:\Users\alice\Desktop".to_string(),
                name: "Desktop".to_string(),
                pinned: true,
            }],
            hotkey_status: HotKeyStatusView {
                active: true,
                shortcut: "Alt+Space".to_string(),
                conflict: None,
            },
            default_file_action: DefaultFileAction::Open,
            dark_mode: true,
            locale: "zh-CN".to_string(),
            index_status: IndexStatusView {
                ready: true,
                indexing: false,
                total_items: 4200,
                message: None,
            },
        };

        let preview_states = vec![
            PreviewUiState::Hidden,
            PreviewUiState::Loading {
                path: r"C:\Users\alice\Documents\Budget 2026.xlsx".to_string(),
            },
            PreviewUiState::Ready(PreviewPayload {
                path: r"C:\Users\alice\Documents\Budget 2026.xlsx".to_string(),
                title: "Budget 2026.xlsx".to_string(),
                format: "xlsx".to_string(),
                token: "tok-1".to_string(),
                url: "https://lumen-local.invalid/preview/tok-1".to_string(),
                csp_nonce: "nonce-xyz".to_string(),
                viewport_height: 460,
                match_count: 3,
                sheet_names: vec!["Overview".to_string(), "Q1".to_string()],
                active_sheet: 1,
            }),
            PreviewUiState::Placeholder {
                name: "Cloud.docx".to_string(),
                path: r"C:\Users\alice\OneDrive\Cloud.docx".to_string(),
                provider: "OneDrive".to_string(),
            },
            PreviewUiState::Unavailable {
                path: r"C:\Users\alice\missing.pdf".to_string(),
                reason: "File not found".to_string(),
            },
        ];

        let mut messages = vec![
            state_update,
            HostToUi::ContextMenuUpdate {
                open: true,
                items: vec![ContextActionItem {
                    id: "open".to_string(),
                    label: "Open".to_string(),
                    shortcut: Some("Enter".to_string()),
                    destructive: false,
                }],
            },
            HostToUi::Toast {
                message: "Copied path".to_string(),
                is_error: false,
            },
        ];
        for state in preview_states {
            messages.push(HostToUi::InlinePreviewUpdate { state });
        }

        for msg in messages {
            let json = serde_json::to_string(&msg).expect("serialize HostToUi");
            let decoded: HostToUi = serde_json::from_str(&json).expect("deserialize HostToUi");
            assert_eq!(decoded, msg);
        }
    }

    #[test]
    fn panel_geometry_compute_size_matches_layout_rules() {
        let shell = PanelGeometry::HEADER_HEIGHT + PanelGeometry::FOOTER_HEIGHT;

        // Compact idle bar: empty query + no rows -> header + footer only.
        assert_eq!(
            PanelGeometry::compute_size(&[], &OverlayState::None, false, true),
            (PanelGeometry::DEFAULT_WIDTH, shell)
        );

        // Non-empty query with zero results + banner -> empty results row + banner.
        assert_eq!(
            PanelGeometry::compute_size(&[], &OverlayState::None, true, false),
            (
                PanelGeometry::DEFAULT_WIDTH,
                shell + PanelGeometry::BANNER_HEIGHT + PanelGeometry::EMPTY_HEIGHT
            )
        );

        // Mixed standard & preview rows, clamped to MAX_VISIBLE_ROWS (8).
        let mut rows = vec![
            sample_row("p1", ResultKind::File, true),
            sample_row("s1", ResultKind::App, false),
        ];
        for i in 2..10 {
            rows.push(sample_row(&format!("r{i}"), ResultKind::File, false));
        }
        // First 8 rows: 1 preview row (60) + 7 standard rows (7 * 44 = 308) = 368.
        assert_eq!(
            PanelGeometry::compute_size(&rows, &OverlayState::None, false, false),
            (PanelGeometry::DEFAULT_WIDTH, shell + 368)
        );

        // Context menu clamps to MAX_VISIBLE_ROWS.
        assert_eq!(
            PanelGeometry::compute_size(
                &rows,
                &OverlayState::ContextMenu { count: 12 },
                false,
                false
            ),
            (
                PanelGeometry::DEFAULT_WIDTH,
                shell + (PanelGeometry::MAX_VISIBLE_ROWS as i32) * PanelGeometry::ROW_HEIGHT
            )
        );

        // Inline preview widens to PREVIEW_WIDTH and enforces minimum body height.
        let one_row = vec![sample_row("s1", ResultKind::File, false)];
        assert_eq!(
            PanelGeometry::compute_size(
                &one_row,
                &OverlayState::InlinePreview {
                    path: r"C:\a.md".to_string()
                },
                false,
                false
            ),
            (
                PanelGeometry::PREVIEW_WIDTH,
                shell + PanelGeometry::INLINE_PREVIEW_MIN_HEIGHT
            )
        );

        // Inline preview expands beyond minimum when 8 preview rows exceed 420px (8 * 60 = 480).
        let eight_preview_rows: Vec<_> = (0..8)
            .map(|i| sample_row(&format!("p{i}"), ResultKind::File, true))
            .collect();
        assert_eq!(
            PanelGeometry::compute_size(
                &eight_preview_rows,
                &OverlayState::InlinePreview {
                    path: r"C:\a.md".to_string()
                },
                true,
                false
            ),
            (
                PanelGeometry::PREVIEW_WIDTH,
                shell + PanelGeometry::BANNER_HEIGHT + 8 * PanelGeometry::PREVIEW_ROW_HEIGHT
            )
        );
    }
}
