//! Result activation, context action menus, and system/shell execution handlers.

use crate::protocol::{ContextActionItem, DefaultFileAction, ResultKind, ResultRow};
use crate::quick_switch::{DialogContext, DialogKind};
use anyhow::{Result, bail};

/// Outcome returned to the host shell after running an action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActionOutcome {
    NoOp,
    DismissPanel,
    FillQuery(String),
    CopyText {
        text: String,
        toast: String,
    },
    DeferredShellAction {
        action_id: String,
        path: String,
    },
    Toast {
        message: String,
        is_error: bool,
    },
    PushFolderScope {
        path: String,
        name: String,
    },
    OpenInlinePreview {
        path: String,
    },
    OpenSettings(Option<String>),
    ActivateSnippet(String),
    PasteClipboard {
        id: String,
        text: String,
    },
    RunWindowCommand(String),
    RunScript(String),
    RunAi {
        mode: String,
        text: String,
        target_lang: Option<String>,
    },
    OpenUrl(String),
    EmptyRecycleBin,
    RunClipboardOcr {
        id: String,
    },
    RunBrowserTabAction {
        action: String,
        row_id: String,
        title: String,
        url: Option<String>,
    },
}

/// Outcome of calling the Windows Recycle Bin shell API off the UI thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecycleBinOutcome {
    Emptied,
    AlreadyEmpty,
    Cancelled,
}

/// Classifies Win32 `SHEmptyRecycleBinW` HRESULT codes, treating `E_UNEXPECTED` (`0x8000FFFF`)
/// as an already-empty Recycle Bin rather than an error.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn classify_empty_recycle_bin_hresult(
    hr: i32,
) -> std::result::Result<RecycleBinOutcome, i32> {
    const HRESULT_S_OK: i32 = 0;
    const HRESULT_ERROR_CANCELLED: i32 = 0x8007_04C7_u32 as i32;
    const HRESULT_E_UNEXPECTED: i32 = 0x8000_FFFF_u32 as i32;

    match hr {
        HRESULT_S_OK => Ok(RecycleBinOutcome::Emptied),
        HRESULT_ERROR_CANCELLED => Ok(RecycleBinOutcome::Cancelled),
        HRESULT_E_UNEXPECTED => Ok(RecycleBinOutcome::AlreadyEmpty),
        other => Err(other),
    }
}

/// Empties the Windows Recycle Bin; MUST be called off the UI thread (not inside `HostCore` borrow).
pub fn empty_recycle_bin() -> Result<RecycleBinOutcome> {
    windows_impl::empty_recycle_bin()
}

/// Copies a file or directory path to the Windows clipboard as `CF_HDROP` without hydrating cloud files.
pub fn copy_file_to_clipboard(path: &std::path::Path) -> Result<()> {
    windows_impl::copy_file_to_clipboard(path)
}

/// Opens the native Windows "Open With" dialog for `path`.
pub fn open_with_dialog(path: &std::path::Path) -> Result<()> {
    windows_impl::open_with_dialog(path)
}

fn is_folder_row(row: &ResultRow) -> bool {
    row.category_badge
        .as_deref()
        .is_some_and(|b| b.eq_ignore_ascii_case("folder"))
        || row.symbol.as_deref() == Some("folder")
}

fn is_uwp_target(path: &str) -> bool {
    path.len() >= 6 && path[..6].eq_ignore_ascii_case("shell:")
}

/// Maps packaged Store/MSIX terminal and shell AUMIDs that ship an official App Execution Alias
/// capable of elevation via `ShellExecuteExW("runas")`.
pub(crate) fn elevatable_uwp_alias(path: &str) -> Option<&'static str> {
    const PREFIX: &str = r"shell:appsfolder\";
    let lower = path.trim().to_ascii_lowercase();
    let aumid = lower.strip_prefix(PREFIX)?;
    if aumid.starts_with("microsoft.windowsterminal_")
        || aumid.starts_with("microsoft.windowsterminalpreview_")
    {
        return Some("wt.exe");
    }
    if aumid.starts_with("microsoft.powershell_") {
        return Some("pwsh.exe");
    }
    None
}

fn is_elevatable_file_extension(path: &str) -> bool {
    let ext = std::path::Path::new(path.trim())
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    matches!(
        ext.as_deref(),
        Some("exe" | "lnk" | "bat" | "cmd" | "ps1" | "msi" | "msc")
    )
}

/// Returns `true` when `row` can safely be offered "Run as Administrator" in context actions.
pub fn supports_run_as_admin(row: &ResultRow) -> bool {
    if row.availability.as_deref() == Some("placeholder") {
        return false;
    }
    let Some(path) = row.path.as_deref().map(str::trim).filter(|p| !p.is_empty()) else {
        return false;
    };
    match row.kind {
        ResultKind::App => {
            if is_uwp_target(path) {
                elevatable_uwp_alias(path).is_some()
            } else {
                validate_local_target(path).is_ok() && is_elevatable_file_extension(path)
            }
        }
        ResultKind::File => {
            !is_folder_row(row)
                && validate_local_target(path).is_ok()
                && is_elevatable_file_extension(path)
        }
        _ => false,
    }
}

/// Builds context menu actions available for `row` (`Ctrl+K` / `Alt+Enter`).
pub fn build_context_actions(
    row: &ResultRow,
    default_file_action: DefaultFileAction,
) -> Vec<ContextActionItem> {
    build_context_actions_for_locale(row, default_file_action, "en")
}

/// Builds localized context menu actions available for `row` (`Ctrl+K` / `Alt+Enter`).
pub fn build_context_actions_localized(
    row: &ResultRow,
    default_file_action: DefaultFileAction,
    is_zh: bool,
) -> Vec<ContextActionItem> {
    build_context_actions_for_locale(
        row,
        default_file_action,
        if is_zh { "zh-Hans" } else { "en" },
    )
}

/// Builds context menu actions localized across all 8 supported locales via `crate::i18n::pick`.
pub fn build_context_actions_for_locale(
    row: &ResultRow,
    default_file_action: DefaultFileAction,
    locale: &str,
) -> Vec<ContextActionItem> {
    build_context_actions_for_locale_with_pin(row, default_file_action, locale, false)
}

/// Builds context menu actions localized across all 8 supported locales, including
/// app pin/unpin state when `row.kind == ResultKind::App`.
pub fn build_context_actions_for_locale_with_pin(
    row: &ResultRow,
    default_file_action: DefaultFileAction,
    locale: &str,
    app_pinned: bool,
) -> Vec<ContextActionItem> {
    build_context_actions_for_locale_with_context(
        row,
        default_file_action,
        locale,
        app_pinned,
        None,
        false,
    )
}

fn build_fill_dialog_action(
    dialog: &DialogContext,
    is_folder: bool,
    locale: &str,
    dialog_is_primary: bool,
) -> ContextActionItem {
    let app = dialog.app_name.trim();
    let has_app = !app.is_empty() && app != "App";
    let label = match (dialog.kind, is_folder, has_app) {
        (DialogKind::Open, false, true) => {
            crate::i18n::t_fmt(locale, "quick_switch.fill_dialog_app", &[("app", app)])
        }
        (DialogKind::Open, false, false) => {
            crate::i18n::t(locale, "quick_switch.fill_dialog").to_string()
        }
        (DialogKind::Open, true, true) => crate::i18n::t_fmt(
            locale,
            "quick_switch.open_folder_in_dialog_app",
            &[("app", app)],
        ),
        (DialogKind::Open, true, false) => {
            crate::i18n::t(locale, "quick_switch.open_folder_in_dialog").to_string()
        }
        (DialogKind::Save, true, true) => crate::i18n::t_fmt(
            locale,
            "quick_switch.switch_save_folder_app",
            &[("app", app)],
        ),
        (DialogKind::Save, true, false) => {
            crate::i18n::t(locale, "quick_switch.switch_save_folder").to_string()
        }
        (DialogKind::Save, false, true) => crate::i18n::t_fmt(
            locale,
            "quick_switch.switch_save_parent_app",
            &[("app", app)],
        ),
        (DialogKind::Save, false, false) => {
            crate::i18n::t(locale, "quick_switch.switch_save_parent").to_string()
        }
    };
    ContextActionItem {
        id: "fill_active_dialog".to_string(),
        label,
        shortcut: dialog_is_primary.then(|| "Enter".to_string()),
        destructive: false,
    }
}

/// Builds context menu actions localized across all 8 supported locales, including
/// app pin/unpin state and optional native file dialog fill action (`fill_active_dialog`).
pub fn build_context_actions_for_locale_with_context(
    row: &ResultRow,
    default_file_action: DefaultFileAction,
    locale: &str,
    app_pinned: bool,
    active_dialog: Option<&DialogContext>,
    dialog_is_primary: bool,
) -> Vec<ContextActionItem> {
    let t = |zh: &str, en: &str| crate::i18n::pick(locale, zh, en).to_string();
    match row.kind {
        ResultKind::File => {
            let mut items = Vec::new();
            if let Some(dialog) = active_dialog {
                items.push(build_fill_dialog_action(
                    dialog,
                    is_folder_row(row),
                    locale,
                    dialog_is_primary,
                ));
            }
            let open_shortcut = if default_file_action == DefaultFileAction::Open {
                (!dialog_is_primary).then(|| "Enter".to_string())
            } else {
                Some("Ctrl+Enter".to_string())
            };
            let reveal_shortcut = if default_file_action == DefaultFileAction::Reveal {
                (!dialog_is_primary).then(|| "Enter".to_string())
            } else {
                Some("Ctrl+Enter".to_string())
            };
            let open_item = ContextActionItem {
                id: "open".to_string(),
                label: t("打开", "Open"),
                shortcut: open_shortcut,
                destructive: false,
            };
            let reveal_item = ContextActionItem {
                id: "reveal".to_string(),
                label: t("在文件夹中显示", "Show in Folder"),
                shortcut: reveal_shortcut,
                destructive: false,
            };

            if default_file_action == DefaultFileAction::Reveal {
                items.push(reveal_item);
                items.push(open_item);
            } else {
                items.push(open_item);
                items.push(reveal_item);
            }

            if supports_run_as_admin(row) {
                items.push(ContextActionItem {
                    id: "run_as_admin".to_string(),
                    label: t("以管理员身份运行", "Run as Administrator"),
                    shortcut: Some("Ctrl+Shift+Enter".to_string()),
                    destructive: false,
                });
            }

            if is_folder_row(row) {
                items.push(ContextActionItem {
                    id: "scope_into".to_string(),
                    label: t("浏览文件夹", "Browse Folder"),
                    shortcut: Some("Tab".to_string()),
                    destructive: false,
                });
                items.push(ContextActionItem {
                    id: "open_terminal_here".to_string(),
                    label: t("在此处打开终端", "Open Terminal Here"),
                    shortcut: None,
                    destructive: false,
                });
                items.push(ContextActionItem {
                    id: "pin_folder".to_string(),
                    label: t("固定目录", "Pin Folder"),
                    shortcut: None,
                    destructive: false,
                });
            } else {
                let preview_label = if row.availability.as_deref() == Some("placeholder") {
                    t("同步并预览", "Sync & Preview")
                } else {
                    t("内嵌预览", "Preview")
                };
                items.push(ContextActionItem {
                    id: "preview".to_string(),
                    label: preview_label,
                    shortcut: Some("Space".to_string()),
                    destructive: false,
                });
                items.push(ContextActionItem {
                    id: "open_with".to_string(),
                    label: t("打开方式…", "Open With…"),
                    shortcut: None,
                    destructive: false,
                });
                items.push(ContextActionItem {
                    id: "open_terminal_here".to_string(),
                    label: t("在此处打开终端", "Open Terminal Here"),
                    shortcut: None,
                    destructive: false,
                });
            }

            items.push(ContextActionItem {
                id: "open_in_ai_menu".to_string(),
                label: crate::i18n::t(locale, "ui.open_in_ai_tool_ellipsis").to_string(),
                shortcut: None,
                destructive: false,
            });

            items.push(ContextActionItem {
                id: "search_in_parent".to_string(),
                label: t("在父目录中搜索", "Search in Parent Folder"),
                shortcut: None,
                destructive: false,
            });
            items.push(ContextActionItem {
                id: "copy_file".to_string(),
                label: t("复制文件", "Copy File"),
                shortcut: None,
                destructive: false,
            });
            items.push(ContextActionItem {
                id: "copy_path".to_string(),
                label: t("复制路径", "Copy Path"),
                shortcut: Some("Ctrl+Alt+C".to_string()),
                destructive: false,
            });
            items.push(ContextActionItem {
                id: "copy_name".to_string(),
                label: t("复制名称", "Copy Name"),
                shortcut: Some("Ctrl+Shift+C".to_string()),
                destructive: false,
            });
            items
        }
        ResultKind::App => {
            let mut items = vec![ContextActionItem {
                id: "launch_app".to_string(),
                label: t("启动应用", "Launch App"),
                shortcut: Some("Enter".to_string()),
                destructive: false,
            }];
            if supports_run_as_admin(row) {
                items.push(ContextActionItem {
                    id: "run_as_admin".to_string(),
                    label: t("以管理员身份运行", "Run as Administrator"),
                    shortcut: Some("Ctrl+Shift+Enter".to_string()),
                    destructive: false,
                });
            }
            if row.path.as_deref().is_some_and(|p| !is_uwp_target(p)) {
                items.push(ContextActionItem {
                    id: "open_location".to_string(),
                    label: t("打开文件位置", "Open File Location"),
                    shortcut: Some("Ctrl+Enter".to_string()),
                    destructive: false,
                });
            }
            items.push(ContextActionItem {
                id: "copy_name".to_string(),
                label: t("复制名称", "Copy Name"),
                shortcut: Some("Ctrl+Shift+C".to_string()),
                destructive: false,
            });
            items.push(ContextActionItem {
                id: "copy_path".to_string(),
                label: t("复制目标路径", "Copy Target"),
                shortcut: Some("Ctrl+Alt+C".to_string()),
                destructive: false,
            });
            if row.path.as_deref().is_some_and(|p| !p.trim().is_empty()) {
                items.push(ContextActionItem {
                    id: if app_pinned { "unpin_app" } else { "pin_app" }.to_string(),
                    label: crate::i18n::pick(
                        locale,
                        if app_pinned {
                            "取消置顶应用"
                        } else {
                            "置顶应用"
                        },
                        if app_pinned { "Unpin App" } else { "Pin App" },
                    )
                    .to_string(),
                    shortcut: None,
                    destructive: false,
                });
            }
            items
        }
        ResultKind::Calculation => vec![ContextActionItem {
            id: "copy_value".to_string(),
            label: t("复制结果", "Copy Result"),
            shortcut: Some("Enter".to_string()),
            destructive: false,
        }],
        ResultKind::WebQuicklink => vec![
            ContextActionItem {
                id: "open_url".to_string(),
                label: t("在浏览器中打开", "Open in Browser"),
                shortcut: Some("Enter".to_string()),
                destructive: false,
            },
            ContextActionItem {
                id: "copy_value".to_string(),
                label: t("复制链接", "Copy URL"),
                shortcut: None,
                destructive: false,
            },
        ],
        ResultKind::SystemAction => vec![ContextActionItem {
            id: row.id.clone(),
            label: row.title.clone(),
            shortcut: Some("Enter".to_string()),
            destructive: row.id == "system:empty_trash",
        }],
        ResultKind::QuickSwitchFolder => {
            let mut items = Vec::new();
            if let Some(dialog) = active_dialog {
                items.push(build_fill_dialog_action(
                    dialog,
                    true,
                    locale,
                    dialog_is_primary,
                ));
            }
            items.extend([
                ContextActionItem {
                    id: "open".to_string(),
                    label: t("打开文件夹", "Open Folder"),
                    shortcut: (!dialog_is_primary).then(|| "Enter".to_string()),
                    destructive: false,
                },
                ContextActionItem {
                    id: "reveal".to_string(),
                    label: t("在文件夹中显示", "Show in Folder"),
                    shortcut: Some("Ctrl+Enter".to_string()),
                    destructive: false,
                },
                ContextActionItem {
                    id: "scope_into".to_string(),
                    label: t("浏览文件夹", "Browse Folder"),
                    shortcut: Some("Tab".to_string()),
                    destructive: false,
                },
                ContextActionItem {
                    id: "open_in_ai_menu".to_string(),
                    label: crate::i18n::t(locale, "ui.open_in_ai_tool_ellipsis").to_string(),
                    shortcut: None,
                    destructive: false,
                },
                ContextActionItem {
                    id: "copy_path".to_string(),
                    label: t("复制路径", "Copy Path"),
                    shortcut: Some("Ctrl+Alt+C".to_string()),
                    destructive: false,
                },
            ]);
            items
        }
        ResultKind::Snippet => vec![
            ContextActionItem {
                id: "activate_snippet".to_string(),
                label: t("使用短语", "Use Snippet"),
                shortcut: Some("Enter".to_string()),
                destructive: false,
            },
            ContextActionItem {
                id: "copy_snippet".to_string(),
                label: t("复制短语", "Copy Snippet"),
                shortcut: Some("Shift+Enter".to_string()),
                destructive: false,
            },
            ContextActionItem {
                id: "toggle_snippet_pin".to_string(),
                label: t("置顶 / 取消置顶首页", "Pin / Unpin Home"),
                shortcut: None,
                destructive: false,
            },
            ContextActionItem {
                id: "manage_snippets".to_string(),
                label: t("管理常用短语…", "Manage Snippets…"),
                shortcut: None,
                destructive: false,
            },
        ],
        ResultKind::ClipboardItem => {
            let is_image_clip = row.symbol.as_deref() == Some("image")
                || matches!(row.category_badge.as_deref(), Some("IMG" | "图片"));
            let mut items = vec![
                ContextActionItem {
                    id: "paste_clipboard".to_string(),
                    label: t("粘贴", "Paste"),
                    shortcut: Some("Enter".to_string()),
                    destructive: false,
                },
                ContextActionItem {
                    id: "copy_clipboard".to_string(),
                    label: t("复制", "Copy"),
                    shortcut: Some("Shift+Enter".to_string()),
                    destructive: false,
                },
            ];
            if is_image_clip {
                items.push(ContextActionItem {
                    id: "clipboard_ocr".to_string(),
                    label: crate::i18n::t(locale, "clipboard.action.ocr").to_string(),
                    shortcut: None,
                    destructive: false,
                });
            }
            items.extend([
                ContextActionItem {
                    id: "clipboard_save_snippet".to_string(),
                    label: t("保存为常用短语…", "Save as Snippet…"),
                    shortcut: None,
                    destructive: false,
                },
                ContextActionItem {
                    id: "clipboard_toggle_pin".to_string(),
                    label: t("置顶 / 取消置顶", "Pin / Unpin"),
                    shortcut: None,
                    destructive: false,
                },
                ContextActionItem {
                    id: "clipboard_delete".to_string(),
                    label: t("删除此条", "Delete Entry"),
                    shortcut: None,
                    destructive: true,
                },
                ContextActionItem {
                    id: "clipboard_clear".to_string(),
                    label: t("清空未置顶历史", "Clear Unpinned"),
                    shortcut: None,
                    destructive: true,
                },
            ]);
            items
        }
        ResultKind::Dictionary => vec![ContextActionItem {
            id: "copy_value".to_string(),
            label: t("复制", "Copy"),
            shortcut: Some("Enter".to_string()),
            destructive: false,
        }],
        ResultKind::Translation => vec![
            ContextActionItem {
                id: "run_ai_translate".to_string(),
                label: t("翻译", "Translate"),
                shortcut: Some("Enter".to_string()),
                destructive: false,
            },
            ContextActionItem {
                id: "copy_value".to_string(),
                label: t("复制文本", "Copy Text"),
                shortcut: None,
                destructive: false,
            },
        ],
        ResultKind::QuickAnswer => vec![
            ContextActionItem {
                id: "run_ai_qa".to_string(),
                label: t("询问 AI", "Ask AI"),
                shortcut: Some("Enter".to_string()),
                destructive: false,
            },
            ContextActionItem {
                id: "copy_value".to_string(),
                label: t("复制问题", "Copy Question"),
                shortcut: None,
                destructive: false,
            },
        ],
        ResultKind::Bookmark => vec![
            ContextActionItem {
                id: "open_url".to_string(),
                label: t("在浏览器中打开", "Open in Browser"),
                shortcut: Some("Enter".to_string()),
                destructive: false,
            },
            ContextActionItem {
                id: "copy_value".to_string(),
                label: t("复制链接", "Copy URL"),
                shortcut: None,
                destructive: false,
            },
        ],
        ResultKind::BrowserTab => {
            if matches!(row.id.as_str(), "tab:empty" | "tab:loading") {
                Vec::new()
            } else {
                vec![
                    ContextActionItem {
                        id: "tab_activate".to_string(),
                        label: crate::i18n::t(locale, "tab.action.activate").to_string(),
                        shortcut: Some("Enter".to_string()),
                        destructive: false,
                    },
                    ContextActionItem {
                        id: "tab_copy_url".to_string(),
                        label: crate::i18n::t(locale, "tab.action.copy_url").to_string(),
                        shortcut: None,
                        destructive: false,
                    },
                    ContextActionItem {
                        id: "tab_copy_markdown".to_string(),
                        label: crate::i18n::t(locale, "tab.action.copy_markdown").to_string(),
                        shortcut: None,
                        destructive: false,
                    },
                    ContextActionItem {
                        id: "tab_close".to_string(),
                        label: crate::i18n::t(locale, "tab.action.close").to_string(),
                        shortcut: None,
                        destructive: true,
                    },
                ]
            }
        }
        ResultKind::WindowAction | ResultKind::Script => {
            vec![ContextActionItem {
                id: row.id.clone(),
                label: row.title.clone(),
                shortcut: Some("Enter".to_string()),
                destructive: false,
            }]
        }
        ResultKind::Settings => vec![ContextActionItem {
            id: if row.id.starts_with("open-settings:") {
                row.id.clone()
            } else {
                "open_settings".to_string()
            },
            label: t("打开偏好设置", "Open Settings"),
            shortcut: Some("Enter".to_string()),
            destructive: false,
        }],
        ResultKind::CommandHint => {
            if row.path.as_deref().is_some_and(|p| !p.is_empty()) {
                vec![ContextActionItem {
                    id: "fill_query".to_string(),
                    label: t("填入指令前缀", "Fill Command Prefix"),
                    shortcut: Some("Enter".to_string()),
                    destructive: false,
                }]
            } else {
                Vec::new()
            }
        }
    }
}

/// Builds the lazy "Open in AI Tool…" secondary context menu localized across all 8 locales.
pub fn build_open_in_ai_submenu_for_locale(
    tools: &[crate::ai_tools::AiTool],
    locale: &str,
) -> Vec<ContextActionItem> {
    let mut items = vec![ContextActionItem {
        id: "open_in_ai_back".to_string(),
        label: crate::i18n::pick(locale, "← 返回", "← Back").to_string(),
        shortcut: None,
        destructive: false,
    }];
    if tools.is_empty() {
        items.push(ContextActionItem {
            id: "open_in_ai_back".to_string(),
            label: crate::i18n::t(locale, "ui.no_ai_tools_detected").to_string(),
            shortcut: None,
            destructive: false,
        });
    } else {
        for tool in tools {
            items.push(ContextActionItem {
                id: format!("open_in_ai:{}", tool.id),
                label: tool.display_name.clone(),
                shortcut: None,
                destructive: false,
            });
        }
    }
    items
}

fn sort_label_colon(locale: &str) -> &'static str {
    match locale {
        "zh-Hans" | "zh-Hant" | "ja" => "：",
        "fr" => " : ",
        _ => ": ",
    }
}

/// Builds the top-level `Ctrl+K` context menu entry for file search sorting (`sort_menu`).
pub fn build_file_sort_menu_entry_for_locale(
    active_sort: lumen_domain::SearchSort,
    locale: &str,
) -> ContextActionItem {
    let label = match active_sort {
        lumen_domain::SearchSort::Relevance => {
            crate::i18n::t(locale, "sort.menu_ellipsis").to_string()
        }
        lumen_domain::SearchSort::TimeDesc => format!(
            "{}{}{}…",
            crate::i18n::t(locale, "sort.label"),
            sort_label_colon(locale),
            crate::i18n::t(locale, "sort.pill.time_desc")
        ),
        lumen_domain::SearchSort::TimeAsc => format!(
            "{}{}{}…",
            crate::i18n::t(locale, "sort.label"),
            sort_label_colon(locale),
            crate::i18n::t(locale, "sort.pill.time_asc")
        ),
        lumen_domain::SearchSort::SizeDesc => format!(
            "{}{}{}…",
            crate::i18n::t(locale, "sort.label"),
            sort_label_colon(locale),
            crate::i18n::t(locale, "sort.pill.size_desc")
        ),
        lumen_domain::SearchSort::SizeAsc => format!(
            "{}{}{}…",
            crate::i18n::t(locale, "sort.label"),
            sort_label_colon(locale),
            crate::i18n::t(locale, "sort.pill.size_asc")
        ),
    };
    ContextActionItem {
        id: "sort_menu".to_string(),
        label,
        shortcut: None,
        destructive: false,
    }
}

/// Builds the secondary `Ctrl+K` sort submenu for file search localized across all 8 locales.
pub fn build_file_sort_submenu_for_locale(
    active_sort: lumen_domain::SearchSort,
    locale: &str,
) -> Vec<ContextActionItem> {
    let mut items = vec![ContextActionItem {
        id: "sort_back".to_string(),
        label: crate::i18n::t(locale, "tray.back_c32ae9").to_string(),
        shortcut: None,
        destructive: false,
    }];
    let options = [
        (
            lumen_domain::SearchSort::Relevance,
            "sort_set:relevance",
            "sort.relevance",
        ),
        (
            lumen_domain::SearchSort::TimeDesc,
            "sort_set:time_desc",
            "sort.time_desc",
        ),
        (
            lumen_domain::SearchSort::TimeAsc,
            "sort_set:time_asc",
            "sort.time_asc",
        ),
        (
            lumen_domain::SearchSort::SizeDesc,
            "sort_set:size_desc",
            "sort.size_desc",
        ),
        (
            lumen_domain::SearchSort::SizeAsc,
            "sort_set:size_asc",
            "sort.size_asc",
        ),
    ];
    for (sort, id, key) in options {
        let base = crate::i18n::t(locale, key);
        let label = if active_sort == sort {
            format!("✓ {base}")
        } else {
            base.to_string()
        };
        items.push(ContextActionItem {
            id: id.to_string(),
            label,
            shortcut: None,
            destructive: false,
        });
    }
    items
}

/// Builds the top-level `Ctrl+K` context menu entry for clipboard sorting (`clipboard_sort_menu`).
pub fn build_clipboard_sort_menu_entry_for_locale(
    active_sort: lumen_domain::SearchSort,
    locale: &str,
) -> ContextActionItem {
    let label = match active_sort {
        lumen_domain::SearchSort::Relevance => {
            crate::i18n::t(locale, "sort.menu_ellipsis").to_string()
        }
        lumen_domain::SearchSort::TimeDesc => format!(
            "{}{}{}…",
            crate::i18n::t(locale, "sort.label"),
            sort_label_colon(locale),
            crate::i18n::t(locale, "clipboard.sort.newest")
        ),
        lumen_domain::SearchSort::TimeAsc => format!(
            "{}{}{}…",
            crate::i18n::t(locale, "sort.label"),
            sort_label_colon(locale),
            crate::i18n::t(locale, "clipboard.sort.oldest")
        ),
        lumen_domain::SearchSort::SizeDesc => format!(
            "{}{}{}…",
            crate::i18n::t(locale, "sort.label"),
            sort_label_colon(locale),
            crate::i18n::t(locale, "sort.pill.size_desc")
        ),
        lumen_domain::SearchSort::SizeAsc => format!(
            "{}{}{}…",
            crate::i18n::t(locale, "sort.label"),
            sort_label_colon(locale),
            crate::i18n::t(locale, "sort.pill.size_asc")
        ),
    };
    ContextActionItem {
        id: "clipboard_sort_menu".to_string(),
        label,
        shortcut: None,
        destructive: false,
    }
}

/// Builds the secondary `Ctrl+K` sort submenu for clipboard history localized across all 8 locales.
pub fn build_clipboard_sort_submenu_for_locale(
    active_sort: lumen_domain::SearchSort,
    locale: &str,
) -> Vec<ContextActionItem> {
    let mut items = vec![ContextActionItem {
        id: "sort_back".to_string(),
        label: crate::i18n::t(locale, "tray.back_c32ae9").to_string(),
        shortcut: None,
        destructive: false,
    }];
    let options = [
        (
            lumen_domain::SearchSort::Relevance,
            "clipboard_sort_set:relevance",
            "clipboard.sort.default",
        ),
        (
            lumen_domain::SearchSort::TimeDesc,
            "clipboard_sort_set:time_desc",
            "clipboard.sort.newest",
        ),
        (
            lumen_domain::SearchSort::TimeAsc,
            "clipboard_sort_set:time_asc",
            "clipboard.sort.oldest",
        ),
    ];
    for (sort, id, key) in options {
        let base = crate::i18n::t(locale, key);
        let label = if active_sort == sort {
            format!("✓ {base}")
        } else {
            base.to_string()
        };
        items.push(ContextActionItem {
            id: id.to_string(),
            label,
            shortcut: None,
            destructive: false,
        });
    }
    items
}

/// Dispatches primary (`Enter`) or alternate (`Ctrl+Enter`) activation for a `ResultRow`.
pub fn activate_result(
    row: &ResultRow,
    default_action: DefaultFileAction,
    alternate: bool,
) -> Result<ActionOutcome> {
    activate_result_localized(row, default_action, alternate, false)
}

/// Dispatches localized primary (`Enter`) or alternate (`Ctrl+Enter`) activation for a `ResultRow`.
pub fn activate_result_localized(
    row: &ResultRow,
    default_action: DefaultFileAction,
    alternate: bool,
    is_zh: bool,
) -> Result<ActionOutcome> {
    let target = row.path.as_deref().unwrap_or(row.title.as_str());
    match row.kind {
        ResultKind::File | ResultKind::QuickSwitchFolder => {
            let action_id = match (default_action, alternate) {
                (DefaultFileAction::Open, false) | (DefaultFileAction::Reveal, true) => "open",
                (DefaultFileAction::Reveal, false) | (DefaultFileAction::Open, true) => "reveal",
            };
            execute_action_localized(action_id, target, is_zh)
        }
        ResultKind::App => {
            let action_id = if alternate && !is_uwp_target(target) {
                "open_location"
            } else {
                "launch_app"
            };
            execute_action_localized(action_id, target, is_zh)
        }
        ResultKind::Calculation | ResultKind::Dictionary => {
            execute_action_localized("copy_value", target, is_zh)
        }
        ResultKind::Snippet => Ok(ActionOutcome::ActivateSnippet(row.id.clone())),
        ResultKind::ClipboardItem => Ok(ActionOutcome::PasteClipboard {
            id: row.id.clone(),
            text: target.to_string(),
        }),
        ResultKind::WebQuicklink | ResultKind::Bookmark => {
            execute_action_localized("open_url", target, is_zh)
        }
        ResultKind::BrowserTab => {
            if matches!(row.id.as_str(), "tab:empty" | "tab:loading") {
                Ok(ActionOutcome::NoOp)
            } else {
                Ok(ActionOutcome::RunBrowserTabAction {
                    action: "activate".to_string(),
                    row_id: row.id.clone(),
                    title: row.title.clone(),
                    url: row.path.clone(),
                })
            }
        }
        ResultKind::SystemAction => execute_action_localized(&row.id, target, is_zh),
        ResultKind::WindowAction => Ok(ActionOutcome::RunWindowCommand(row.id.clone())),
        ResultKind::Script => Ok(ActionOutcome::RunScript(row.id.clone())),
        ResultKind::Translation => Ok(ActionOutcome::RunAi {
            mode: "translate".to_string(),
            text: target.to_string(),
            target_lang: None,
        }),
        ResultKind::QuickAnswer => Ok(ActionOutcome::RunAi {
            mode: "qa".to_string(),
            text: target.to_string(),
            target_lang: None,
        }),
        ResultKind::Settings => {
            let tab = row
                .id
                .strip_prefix("open-settings:")
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string);
            Ok(ActionOutcome::OpenSettings(tab))
        }
        ResultKind::CommandHint => match row.path.as_deref() {
            Some(prefix) if !prefix.is_empty() => Ok(ActionOutcome::FillQuery(prefix.to_string())),
            _ => Ok(ActionOutcome::NoOp),
        },
    }
}

/// Validates and launches an HTTP(S) URL in the user's default browser.
pub fn open_validated_url(url: &str) -> Result<()> {
    let trimmed = url.trim();
    validate_http_url(trimmed)?;
    windows_impl::shell_open(trimmed, None, None)
}

/// Executes a named action against a result target path or identifier.
pub fn execute_action(action_id: &str, path: &str) -> Result<ActionOutcome> {
    execute_action_localized(action_id, path, false)
}

/// Executes a named action against a result target path or identifier with localized copy toasts.
pub fn execute_action_localized(action_id: &str, path: &str, is_zh: bool) -> Result<ActionOutcome> {
    let trimmed = path.trim();
    match action_id {
        "fill_query" => {
            if trimmed.is_empty() {
                Ok(ActionOutcome::NoOp)
            } else {
                Ok(ActionOutcome::FillQuery(path.to_string()))
            }
        }
        "preview" => {
            if trimmed.is_empty() {
                return Ok(ActionOutcome::Toast {
                    message: if is_zh {
                        "没有可预览的目标路径"
                    } else {
                        "No target path to preview"
                    }
                    .to_string(),
                    is_error: true,
                });
            }
            Ok(ActionOutcome::OpenInlinePreview {
                path: trimmed.to_string(),
            })
        }
        "scope_into" => {
            if trimmed.is_empty() {
                return Ok(ActionOutcome::NoOp);
            }
            Ok(ActionOutcome::PushFolderScope {
                path: trimmed.to_string(),
                name: extract_copy_name(trimmed),
            })
        }
        "open" => {
            if trimmed.is_empty() {
                bail!("missing target path for open");
            }
            if is_http_like(trimmed) {
                validate_http_url(trimmed)?;
            } else if is_uwp_target(trimmed) {
                validate_shell_apps_uri(trimmed)?;
            } else {
                validate_local_target(trimmed)?;
            }
            Ok(ActionOutcome::DeferredShellAction {
                action_id: "open".to_string(),
                path: trimmed.to_string(),
            })
        }
        "launch_app" => {
            validate_app_target(trimmed)?;
            Ok(ActionOutcome::DeferredShellAction {
                action_id: "launch_app".to_string(),
                path: trimmed.to_string(),
            })
        }
        "run_as_admin" => {
            validate_run_as_admin_target(trimmed)?;
            Ok(ActionOutcome::DeferredShellAction {
                action_id: "run_as_admin".to_string(),
                path: trimmed.to_string(),
            })
        }
        "open_url" => {
            validate_http_url(trimmed)?;
            Ok(ActionOutcome::OpenUrl(trimmed.to_string()))
        }
        "activate_snippet" => {
            if trimmed.is_empty() {
                bail!("missing snippet id");
            }
            Ok(ActionOutcome::ActivateSnippet(trimmed.to_string()))
        }
        "paste_clipboard" => {
            if trimmed.is_empty() {
                bail!("nothing to paste");
            }
            Ok(ActionOutcome::PasteClipboard {
                id: String::new(),
                text: trimmed.to_string(),
            })
        }
        "clipboard_ocr" => Ok(ActionOutcome::RunClipboardOcr {
            id: trimmed.to_string(),
        }),
        "tab_activate" | "tab_close" | "tab_copy_url" | "tab_copy_markdown" => {
            let sub_action = action_id.strip_prefix("tab_").unwrap_or("activate");
            Ok(ActionOutcome::RunBrowserTabAction {
                action: sub_action.to_string(),
                row_id: trimmed.to_string(),
                title: String::new(),
                url: None,
            })
        }
        "run_ai_translate" => Ok(ActionOutcome::RunAi {
            mode: "translate".to_string(),
            text: trimmed.to_string(),
            target_lang: None,
        }),
        "run_ai_qa" => Ok(ActionOutcome::RunAi {
            mode: "qa".to_string(),
            text: trimmed.to_string(),
            target_lang: None,
        }),
        "open_settings" | "system:settings" => Ok(ActionOutcome::OpenSettings(None)),
        other if other.starts_with("open-settings:") => {
            let tab = other
                .strip_prefix("open-settings:")
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string);
            Ok(ActionOutcome::OpenSettings(tab))
        }
        "run_window_command" => {
            if trimmed.is_empty() {
                bail!("missing window command id");
            }
            Ok(ActionOutcome::RunWindowCommand(trimmed.to_string()))
        }
        "run_script" => {
            if trimmed.is_empty() {
                bail!("missing script id");
            }
            Ok(ActionOutcome::RunScript(trimmed.to_string()))
        }
        "reveal" | "open_location" => {
            validate_local_target(trimmed)?;
            Ok(ActionOutcome::DeferredShellAction {
                action_id: action_id.to_string(),
                path: trimmed.to_string(),
            })
        }
        "open_terminal" | "open_terminal_here" => {
            validate_local_target(trimmed)?;
            Ok(ActionOutcome::DeferredShellAction {
                action_id: action_id.to_string(),
                path: trimmed.to_string(),
            })
        }
        other if other.starts_with("open_in_ai:") => {
            validate_local_target(trimmed)?;
            Ok(ActionOutcome::DeferredShellAction {
                action_id: other.to_string(),
                path: trimmed.to_string(),
            })
        }
        "copy_file" | "open_with" => {
            validate_local_target(trimmed)?;
            Ok(ActionOutcome::DeferredShellAction {
                action_id: action_id.to_string(),
                path: trimmed.to_string(),
            })
        }
        "copy_path" | "copy_value" | "copy" | "copy_clipboard" => {
            if trimmed.is_empty() {
                bail!("nothing to copy");
            }
            Ok(ActionOutcome::CopyText {
                toast: format_copied_toast(trimmed, is_zh),
                text: trimmed.to_string(),
            })
        }
        "copy_name" => {
            if trimmed.is_empty() {
                bail!("nothing to copy");
            }
            let name = extract_copy_name(trimmed);
            Ok(ActionOutcome::CopyText {
                toast: format_copied_toast(&name, is_zh),
                text: name,
            })
        }
        "run_system" => execute_action_localized(trimmed, "", is_zh),
        "system:lock" | "lock" => Ok(ActionOutcome::DeferredShellAction {
            action_id: "system:lock".to_string(),
            path: String::new(),
        }),
        "system:sleep" | "sleep" => Ok(ActionOutcome::DeferredShellAction {
            action_id: "system:sleep".to_string(),
            path: String::new(),
        }),
        "system:empty_trash" | "system:empty-trash" | "empty_trash" => {
            Ok(ActionOutcome::EmptyRecycleBin)
        }
        "system:mute" | "mute" => Ok(ActionOutcome::DeferredShellAction {
            action_id: "system:mute".to_string(),
            path: String::new(),
        }),
        "system:unmute" | "unmute" => Ok(ActionOutcome::DeferredShellAction {
            action_id: "system:unmute".to_string(),
            path: String::new(),
        }),
        other if other.starts_with("window:") => {
            Ok(ActionOutcome::RunWindowCommand(other.to_string()))
        }
        other if other.starts_with("script:") => Ok(ActionOutcome::RunScript(other.to_string())),
        other => bail!("unsupported action: {other}"),
    }
}

/// Executes a validated OS/COM shell action outside UI `RefCell` borrows and the message pump.
pub fn perform_deferred_shell_action(action_id: &str, path: &str) -> Result<()> {
    let trimmed = path.trim();
    match action_id {
        "open" => {
            if trimmed.is_empty() {
                bail!("missing target path for open");
            }
            if is_http_like(trimmed) {
                validate_http_url(trimmed)?;
            } else if is_uwp_target(trimmed) {
                validate_shell_apps_uri(trimmed)?;
            } else {
                validate_local_target(trimmed)?;
            }
            windows_impl::shell_open(trimmed, None, None)
        }
        "launch_app" => {
            validate_app_target(trimmed)?;
            windows_impl::shell_open(trimmed, None, None)
        }
        "run_as_admin" => {
            validate_run_as_admin_target(trimmed)?;
            windows_impl::shell_run_as_admin(trimmed)
        }
        "reveal" | "open_location" => {
            validate_local_target(trimmed)?;
            let explorer = || windows_impl::reveal_in_explorer(trimmed);
            #[cfg(windows)]
            {
                crate::file_manager::reveal(trimmed, explorer)
            }
            #[cfg(not(windows))]
            {
                explorer()
            }
        }
        "open_terminal" | "open_terminal_here" => {
            validate_local_target(trimmed)?;
            windows_impl::open_terminal_here(trimmed)
        }
        other if other.starts_with("open_in_ai:") => {
            validate_local_target(trimmed)?;
            let tool_id = other.trim_start_matches("open_in_ai:");
            windows_impl::open_in_ai_tool(tool_id, trimmed)
        }
        "copy_file" => {
            validate_local_target(trimmed)?;
            windows_impl::copy_file_to_clipboard(std::path::Path::new(trimmed))
        }
        "open_with" => {
            validate_local_target(trimmed)?;
            windows_impl::open_with_dialog(std::path::Path::new(trimmed))
        }
        "system:lock" | "lock" => windows_impl::lock_workstation(),
        "system:sleep" | "sleep" => windows_impl::sleep_system(),
        "system:mute" | "mute" => windows_impl::set_system_mute(true),
        "system:unmute" | "unmute" => windows_impl::set_system_mute(false),
        other => bail!("unsupported deferred shell action: {other}"),
    }
}

fn is_http_like(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// Strictly permits only `https://` or `http://` URLs with a non-empty host and no control/whitespace chars.
pub(crate) fn validate_http_url(url: &str) -> Result<()> {
    let lower = url.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .ok_or_else(|| anyhow::anyhow!("blocked non-HTTP(S) URL scheme"))?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty()
        || host.starts_with('.')
        || url
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '<' | '>'))
    {
        bail!("invalid HTTP(S) URL");
    }
    Ok(())
}

fn validate_shell_apps_uri(uri: &str) -> Result<()> {
    const PREFIX: &str = r"shell:appsfolder\";
    let lower = uri.to_ascii_lowercase();
    let Some(aumid) = lower.strip_prefix(PREFIX) else {
        bail!("unsupported shell URI: only shell:AppsFolder\\<AUMID> is allowed");
    };
    if aumid.is_empty()
        || uri
            .chars()
            .any(|c| c.is_control() || matches!(c, '"' | '<' | '>' | '|'))
    {
        bail!("invalid AppsFolder target");
    }
    Ok(())
}

fn validate_local_target(path: &str) -> Result<()> {
    if path.is_empty()
        || is_uwp_target(path)
        || is_http_like(path)
        || path.to_ascii_lowercase().starts_with("javascript:")
        || path.to_ascii_lowercase().starts_with("vbscript:")
        || path.to_ascii_lowercase().starts_with("file:")
        || path.chars().any(char::is_control)
    {
        bail!("invalid local filesystem path");
    }
    Ok(())
}

fn validate_app_target(target: &str) -> Result<()> {
    if target.is_empty() || target.chars().any(char::is_control) {
        bail!("invalid app launch target");
    }
    if is_uwp_target(target) {
        return validate_shell_apps_uri(target);
    }
    validate_local_target(target)
}

fn validate_run_as_admin_target(target: &str) -> Result<()> {
    if target.is_empty() || target.chars().any(char::is_control) || target.contains('"') {
        bail!("invalid elevated launch target");
    }
    if is_uwp_target(target) {
        validate_shell_apps_uri(target)?;
        if elevatable_uwp_alias(target).is_none() {
            bail!("packaged Store app does not support Run as Administrator");
        }
        return Ok(());
    }
    validate_local_target(target)?;
    if !is_elevatable_file_extension(target) {
        bail!("target file type does not support Run as Administrator");
    }
    Ok(())
}

pub(crate) fn extract_copy_name(path: &str) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    if let Some(last) = trimmed.rsplit(['\\', '/']).next().filter(|s| !s.is_empty()) {
        return last.to_string();
    }
    path.to_string()
}

fn truncate_for_toast(text: &str) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(48).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

pub(crate) fn format_copied_toast(text: &str, is_zh: bool) -> String {
    let preview = truncate_for_toast(text);
    if is_zh {
        format!("已复制：{preview}")
    } else {
        format!("Copied: {preview}")
    }
}

#[cfg(not(windows))]
mod windows_impl {
    use anyhow::{Result, bail};

    pub fn shell_open(_target: &str, _params: Option<&str>, _dir: Option<&str>) -> Result<()> {
        bail!("Shell execution is only supported on Windows")
    }

    pub fn shell_run_as_admin(_target: &str) -> Result<()> {
        bail!("Run as Administrator is only supported on Windows")
    }

    pub fn reveal_in_explorer(_path: &str) -> Result<()> {
        bail!("Explorer reveal is only supported on Windows")
    }

    pub fn open_terminal_here(_path: &str) -> Result<()> {
        bail!("Open terminal here is only supported on Windows")
    }

    pub fn open_in_ai_tool(_tool_id: &str, _path: &str) -> Result<()> {
        bail!("Open in AI tool is only supported on Windows")
    }

    pub fn lock_workstation() -> Result<()> {
        bail!("LockWorkStation is only supported on Windows")
    }

    pub fn sleep_system() -> Result<()> {
        bail!("System sleep is only supported on Windows")
    }

    pub fn empty_recycle_bin() -> Result<super::RecycleBinOutcome> {
        bail!("Empty Recycle Bin is only supported on Windows")
    }

    pub fn set_system_mute(_mute: bool) -> Result<()> {
        bail!("Audio mute control is only supported on Windows")
    }

    pub fn copy_file_to_clipboard(_path: &std::path::Path) -> Result<()> {
        bail!("Copying file to clipboard is only supported on Windows")
    }

    pub fn open_with_dialog(_path: &std::path::Path) -> Result<()> {
        bail!("Open With dialog is only supported on Windows")
    }
}

#[cfg(windows)]
mod windows_impl {
    use anyhow::{Context, Result, bail};
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use windows::Win32::Foundation::{GlobalFree, HANDLE, POINT, S_FALSE, S_OK};
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{
        IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
        IBindCtx,
    };
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows::Win32::System::Ole::CF_HDROP;
    use windows::Win32::System::Power::SetSuspendState;
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{
        DROPFILES, ILCreateFromPathW, ILFree, OAIF_ALLOW_REGISTRATION, OAIF_EXEC, OPENASINFO,
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHEmptyRecycleBinW,
        SHOpenFolderAndSelectItems, SHOpenWithDialog, SHParseDisplayName, ShellExecuteExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows_core::{BOOL, IUnknown, PCWSTR};

    #[link(name = "user32")]
    unsafe extern "system" {
        fn LockWorkStation() -> BOOL;
    }

    struct CoInitGuard {
        should_uninit: bool,
    }

    impl CoInitGuard {
        fn apartment() -> Self {
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            let should_uninit = hr == S_OK || hr == S_FALSE;
            Self { should_uninit }
        }
    }

    impl Drop for CoInitGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe { CoUninitialize() };
            }
        }
    }

    struct PidlGuard(*mut ITEMIDLIST);

    impl Drop for PidlGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { ILFree(Some(self.0)) };
            }
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn shell_execute(
        verb: &str,
        target: &str,
        params: Option<&str>,
        dir: Option<&str>,
        ignore_cancel: bool,
    ) -> Result<()> {
        let _co = CoInitGuard::apartment();
        let verb_w = to_wide(verb);
        let file_w = to_wide(target);
        let params_w = params.map(to_wide);
        let dir_w = dir.map(to_wide);

        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
            lpVerb: PCWSTR::from_raw(verb_w.as_ptr()),
            lpFile: PCWSTR::from_raw(file_w.as_ptr()),
            lpParameters: params_w
                .as_ref()
                .map_or(PCWSTR::null(), |v| PCWSTR::from_raw(v.as_ptr())),
            lpDirectory: dir_w
                .as_ref()
                .map_or(PCWSTR::null(), |v| PCWSTR::from_raw(v.as_ptr())),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };

        const HRESULT_ERROR_CANCELLED: i32 = 0x8007_04C7_u32 as i32;
        match unsafe { ShellExecuteExW(&mut sei) } {
            Ok(()) => Ok(()),
            Err(err) if ignore_cancel && err.code().0 == HRESULT_ERROR_CANCELLED => Ok(()),
            Err(err) => {
                Err(err).with_context(|| format!("ShellExecuteExW({verb}) failed for `{target}`"))
            }
        }
    }

    pub fn shell_open(target: &str, params: Option<&str>, dir: Option<&str>) -> Result<()> {
        shell_execute("open", target, params, dir, false)
    }

    fn ensure_not_cloud_placeholder(path: &Path) -> Result<()> {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
        const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
        const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
        const CLOUD_PLACEHOLDER_MASK: u32 = FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;

        if let Ok(meta) = std::fs::symlink_metadata(path)
            && (meta.file_attributes() & CLOUD_PLACEHOLDER_MASK) != 0
        {
            bail!("online-only cloud placeholder cannot run as administrator");
        }
        Ok(())
    }

    pub fn shell_run_as_admin(target: &str) -> Result<()> {
        if let Some(alias) = super::elevatable_uwp_alias(target) {
            return shell_execute("runas", alias, None, None, true);
        }
        let path = Path::new(target);
        ensure_not_cloud_placeholder(path)?;

        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        if ext.as_deref() == Some("ps1") {
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| p.to_string_lossy().into_owned());
            let args = format!("-NoLogo -NoExit -File \"{target}\"");
            return shell_execute(
                "runas",
                "powershell.exe",
                Some(&args),
                parent.as_deref(),
                true,
            );
        }
        if ext.as_deref() == Some("msi") {
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| p.to_string_lossy().into_owned());
            let args = format!("/i \"{target}\"");
            return shell_execute("runas", "msiexec.exe", Some(&args), parent.as_deref(), true);
        }

        // Preserve Start Menu `.lnk` shortcut's own WorkingDirectory by passing `lpDirectory = None`.
        let dir = if ext.as_deref() == Some("lnk") {
            None
        } else {
            path.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| p.to_string_lossy().into_owned())
        };
        shell_execute("runas", target, None, dir.as_deref(), true)
    }

    pub fn reveal_in_explorer(path: &str) -> Result<()> {
        let _co = CoInitGuard::apartment();
        let wide: Vec<u16> = Path::new(path)
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();

        let mut pidl_raw = unsafe { ILCreateFromPathW(PCWSTR::from_raw(wide.as_ptr())) };
        if pidl_raw.is_null() {
            unsafe {
                SHParseDisplayName(
                    PCWSTR::from_raw(wide.as_ptr()),
                    None::<&IBindCtx>,
                    &mut pidl_raw,
                    0,
                    None,
                )
            }
            .with_context(|| format!("failed to resolve Explorer PIDL for `{path}`"))?;
        }
        if pidl_raw.is_null() {
            bail!("null PIDL for `{path}`");
        }
        let _pidl = PidlGuard(pidl_raw);

        unsafe { SHOpenFolderAndSelectItems(pidl_raw, None, 0) }
            .with_context(|| format!("SHOpenFolderAndSelectItems failed for `{path}`"))
    }

    pub fn open_terminal_here(path: &str) -> Result<()> {
        let candidate = Path::new(path);
        let dir = if candidate.is_dir() {
            candidate
        } else {
            candidate
                .parent()
                .filter(|p| p.is_dir())
                .ok_or_else(|| anyhow::anyhow!("target folder does not exist: {path}"))?
        };
        let dir_str = dir.to_string_lossy();
        let trimmed_dir = dir_str.trim_end_matches(['\\', '/']);
        let safe_arg_dir = if trimmed_dir.len() == 2 && trimmed_dir.as_bytes()[1] == b':' {
            format!(r"{trimmed_dir}\.")
        } else {
            trimmed_dir.replace('"', "")
        };
        let wt_args = format!("-d \"{safe_arg_dir}\"");
        if shell_open("wt.exe", Some(&wt_args), Some(&dir_str)).is_ok() {
            return Ok(());
        }
        shell_open("cmd.exe", Some("/K"), Some(&dir_str))
    }

    pub fn open_in_ai_tool(tool_id: &str, path: &str) -> Result<()> {
        let dir = crate::ai_tools::target_directory(Path::new(path))
            .filter(|p| p.is_dir())
            .ok_or_else(|| anyhow::anyhow!("target folder does not exist: {path}"))?;
        let tool = crate::ai_tools::discover_installed()
            .into_iter()
            .find(|t| t.id == tool_id)
            .ok_or_else(|| anyhow::anyhow!("AI tool not installed: {tool_id}"))?;
        let dir_str = dir.to_string_lossy();
        match tool.kind {
            crate::ai_tools::AiToolKind::DesktopApp {
                executable,
                copies_path_instead_of_open_files,
            } => {
                let exe_str = executable.to_string_lossy();
                if copies_path_instead_of_open_files {
                    // Clipboard path handoff is already performed via `HostEffect::CopyText` in `shell.rs`.
                    shell_open(&exe_str, None, Some(&dir_str))
                } else {
                    let args = format!("\"{}\"", dir_str.replace('"', ""));
                    shell_open(&exe_str, Some(&args), Some(&dir_str))
                }
            }
            crate::ai_tools::AiToolKind::Cli { executable, args } => {
                let encoded =
                    crate::ai_tools::build_encoded_powershell_command(&dir, &executable, &args);
                let trimmed_dir = dir_str.trim_end_matches(['\\', '/']);
                let safe_arg_dir = if trimmed_dir.len() == 2 && trimmed_dir.as_bytes()[1] == b':' {
                    format!(r"{trimmed_dir}\.")
                } else {
                    trimmed_dir.replace('"', "")
                };
                let wt_args = format!(
                    "-d \"{safe_arg_dir}\" powershell.exe -NoLogo -NoExit -EncodedCommand {encoded}"
                );
                if shell_open("wt.exe", Some(&wt_args), Some(&dir_str)).is_ok() {
                    return Ok(());
                }
                let ps_args = format!("-NoLogo -NoExit -EncodedCommand {encoded}");
                shell_open("powershell.exe", Some(&ps_args), Some(&dir_str))
            }
        }
    }

    pub fn lock_workstation() -> Result<()> {
        if !unsafe { LockWorkStation() }.as_bool() {
            bail!("LockWorkStation failed");
        }
        Ok(())
    }

    pub fn sleep_system() -> Result<()> {
        if !unsafe { SetSuspendState(false, false, false) } {
            bail!("SetSuspendState failed");
        }
        Ok(())
    }

    pub fn empty_recycle_bin() -> Result<super::RecycleBinOutcome> {
        let _co = CoInitGuard::apartment();
        let res = unsafe { SHEmptyRecycleBinW(None, PCWSTR::null(), 0) };
        match res {
            Ok(()) => Ok(super::RecycleBinOutcome::Emptied),
            Err(err) => match super::classify_empty_recycle_bin_hresult(err.code().0) {
                Ok(outcome) => Ok(outcome),
                Err(_) => Err(err).context("SHEmptyRecycleBinW failed"),
            },
        }
    }

    pub fn set_system_mute(mute: bool) -> Result<()> {
        let _co = CoInitGuard::apartment();
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None::<&IUnknown>, CLSCTX_ALL) }
                .context("failed to create MMDeviceEnumerator")?;
        let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
            .context("failed to get default audio output endpoint")?;
        let volume: IAudioEndpointVolume = unsafe { device.Activate(CLSCTX_ALL, None) }
            .context("failed to activate IAudioEndpointVolume")?;
        unsafe { volume.SetMute(mute, core::ptr::null()) }
            .context("IAudioEndpointVolume::SetMute failed")
    }

    struct ClipboardGuard;

    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseClipboard();
            }
        }
    }

    pub fn copy_file_to_clipboard(path: &Path) -> Result<()> {
        if path.as_os_str().is_empty() {
            bail!("missing file path for copy_file_to_clipboard");
        }
        // Encode path-only UTF-16 double-NUL payload; never open or read the file to avoid cloud hydration.
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        if wide.contains(&0) {
            bail!("file path contains NUL byte");
        }
        wide.push(0);
        wide.push(0);

        let header_size = std::mem::size_of::<DROPFILES>();
        let payload_bytes = wide.len() * std::mem::size_of::<u16>();
        let total_bytes = header_size + payload_bytes;

        let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE, total_bytes) }
            .context("GlobalAlloc failed for CF_HDROP")?;
        let ptr = unsafe { GlobalLock(hmem) };
        if ptr.is_null() {
            unsafe {
                let _ = GlobalFree(Some(hmem));
            }
            bail!("GlobalLock failed for CF_HDROP");
        }
        let dropfiles = DROPFILES {
            pFiles: header_size as u32,
            pt: POINT::default(),
            fNC: BOOL(0),
            fWide: BOOL(1),
        };
        unsafe {
            ptr.cast::<DROPFILES>().write(dropfiles);
            std::ptr::copy_nonoverlapping(
                wide.as_ptr(),
                ptr.cast::<u8>().add(header_size).cast::<u16>(),
                wide.len(),
            );
            let _ = GlobalUnlock(hmem);
        }

        if let Err(err) = unsafe { OpenClipboard(None) } {
            unsafe {
                let _ = GlobalFree(Some(hmem));
            }
            return Err(err).context("OpenClipboard failed");
        }
        let _clipboard = ClipboardGuard;

        if let Err(err) = unsafe { EmptyClipboard() } {
            unsafe {
                let _ = GlobalFree(Some(hmem));
            }
            return Err(err).context("EmptyClipboard failed");
        }

        if let Err(err) = unsafe { SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(hmem.0))) } {
            unsafe {
                let _ = GlobalFree(Some(hmem));
            }
            return Err(err).context("SetClipboardData(CF_HDROP) failed");
        }
        // OS owns `hmem` once SetClipboardData succeeds.
        Ok(())
    }

    pub fn open_with_dialog(path: &Path) -> Result<()> {
        if path.as_os_str().is_empty() {
            bail!("missing file path for open_with_dialog");
        }
        let _co = CoInitGuard::apartment();
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let info = OPENASINFO {
            pcszFile: PCWSTR::from_raw(wide.as_ptr()),
            pcszClass: PCWSTR::null(),
            oaifInFlags: OAIF_ALLOW_REGISTRATION | OAIF_EXEC,
        };
        const HRESULT_ERROR_CANCELLED: i32 = 0x8007_04C7_u32 as i32;
        match unsafe { SHOpenWithDialog(None, &info) } {
            Ok(()) => Ok(()),
            Err(err) if err.code().0 == HRESULT_ERROR_CANCELLED => Ok(()),
            Err(err) => Err(err).context("SHOpenWithDialog failed"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(
        kind: ResultKind,
        id: &str,
        title: &str,
        path: Option<&str>,
        badge: Option<&str>,
    ) -> ResultRow {
        ResultRow {
            id: id.to_string(),
            title: title.to_string(),
            subtitle: String::new(),
            path: path.map(str::to_string),
            kind,
            availability: Some("local".to_string()),
            category_badge: badge.map(str::to_string),
            icon_data_uri: None,
            symbol: None,
            snippet: None,
            pdf_page: None,
            has_preview: false,
            highlight_ranges: Vec::new(),
            mtime: None,
            size_bytes: None,
        }
    }

    #[test]
    fn context_actions_adapt_to_result_kind_and_default_file_action() {
        let file = row(
            ResultKind::File,
            "1",
            "Budget 2026.xlsx",
            Some(r"C:\Users\alice\Documents\Budget 2026.xlsx"),
            Some("XLSX"),
        );
        let open_first = build_context_actions(&file, DefaultFileAction::Open);
        assert_eq!(open_first[0].id, "open");
        assert_eq!(open_first[1].id, "reveal");
        assert!(
            open_first
                .iter()
                .any(|a| a.id == "preview" && a.shortcut.as_deref() == Some("Space"))
        );
        assert!(open_first.iter().any(|a| a.id == "open_with"));
        assert!(open_first.iter().any(|a| a.id == "open_terminal_here"));
        assert!(open_first.iter().any(|a| a.id == "search_in_parent"));
        assert!(open_first.iter().any(|a| a.id == "copy_file"));
        assert!(open_first.iter().any(|a| a.id == "copy_path"));
        assert!(open_first.iter().any(|a| a.id == "copy_name"));
        assert!(!open_first.iter().any(|a| a.id == "scope_into"));
        assert!(!open_first.iter().any(|a| a.id == "pin_folder"));

        let reveal_first = build_context_actions(&file, DefaultFileAction::Reveal);
        assert_eq!(reveal_first[0].id, "reveal");
        assert_eq!(reveal_first[1].id, "open");

        let folder = row(
            ResultKind::File,
            "2",
            "Documents",
            Some(r"C:\Users\alice\Documents"),
            Some("Folder"),
        );
        let folder_actions = build_context_actions(&folder, DefaultFileAction::Open);
        assert!(folder_actions.iter().any(|a| a.id == "scope_into"));
        assert!(folder_actions.iter().any(|a| a.id == "open_terminal_here"));
        assert!(folder_actions.iter().any(|a| a.id == "pin_folder"));
        assert!(folder_actions.iter().any(|a| a.id == "search_in_parent"));
        assert!(folder_actions.iter().any(|a| a.id == "copy_file"));
        assert!(!folder_actions.iter().any(|a| a.id == "preview"));
        assert!(!folder_actions.iter().any(|a| a.id == "open_with"));

        let uwp_app = row(
            ResultKind::App,
            "app:calc",
            "Calculator",
            Some(r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"),
            Some("App"),
        );
        let uwp_actions = build_context_actions(&uwp_app, DefaultFileAction::Open);
        assert_eq!(uwp_actions[0].id, "launch_app");
        assert!(!uwp_actions.iter().any(|a| a.id == "open_location"));

        let desktop_app = row(
            ResultKind::App,
            "app:vscode",
            "Visual Studio Code",
            Some(r"C:\Apps\Visual Studio Code.lnk"),
            Some("App"),
        );
        let desktop_actions = build_context_actions(&desktop_app, DefaultFileAction::Open);
        assert!(desktop_actions.iter().any(|a| a.id == "open_location"));

        let calc = row(
            ResultKind::Calculation,
            "calculation",
            "42",
            Some("42"),
            Some("Calc"),
        );
        assert_eq!(
            build_context_actions(&calc, DefaultFileAction::Open)
                .into_iter()
                .map(|a| a.id)
                .collect::<Vec<_>>(),
            vec!["copy_value"]
        );

        let web = row(
            ResultKind::WebQuicklink,
            "quicklink:github",
            "Search GitHub: lumen",
            Some("https://github.com/search?q=lumen"),
            Some("Web"),
        );
        assert_eq!(
            build_context_actions(&web, DefaultFileAction::Open)
                .into_iter()
                .map(|a| a.id)
                .collect::<Vec<_>>(),
            vec!["open_url", "copy_value"]
        );

        let trash = row(
            ResultKind::SystemAction,
            "system:empty_trash",
            "Empty Recycle Bin",
            Some("system:empty_trash"),
            Some("System"),
        );
        let trash_actions = build_context_actions(&trash, DefaultFileAction::Open);
        assert_eq!(trash_actions[0].id, "system:empty_trash");
        assert!(trash_actions[0].destructive);
    }

    #[test]
    fn preview_scope_into_and_url_validation_work_cross_platform() {
        assert_eq!(
            execute_action("preview", r"C:\Users\alice\notes.md").unwrap(),
            ActionOutcome::OpenInlinePreview {
                path: r"C:\Users\alice\notes.md".to_string()
            }
        );
        assert_eq!(
            execute_action("scope_into", r"C:\Users\alice\Documents\").unwrap(),
            ActionOutcome::PushFolderScope {
                path: r"C:\Users\alice\Documents\".to_string(),
                name: "Documents".to_string()
            }
        );

        assert!(validate_http_url("https://github.com/search?q=lumen").is_ok());
        assert!(validate_http_url("http://localhost:8080/test").is_ok());
        assert!(validate_http_url("javascript:alert(1)").is_err());
        assert!(validate_http_url("file:///C:/Windows/win.ini").is_err());
        assert!(validate_http_url("https://evil.com/q?a=1\ncmd").is_err());

        assert!(execute_action("open_url", "javascript:alert(1)").is_err());
        assert!(execute_action("launch_app", "https://example.com").is_err());
        assert!(execute_action("open", r"shell:RecycleBinFolder").is_err());
        assert!(execute_action("unknown_action", "x").is_err());

        assert_eq!(
            extract_copy_name(r"C:\Users\alice\Budget 2026.xlsx"),
            "Budget 2026.xlsx"
        );
        assert_eq!(extract_copy_name("plain-name"), "plain-name");

        let calc_row = row(
            ResultKind::Calculation,
            "calculation",
            "1,200",
            Some("1200"),
            Some("Calc"),
        );
        assert_eq!(
            activate_result(&calc_row, DefaultFileAction::Open, false).unwrap(),
            ActionOutcome::CopyText {
                text: "1200".to_string(),
                toast: "Copied: 1200".to_string(),
            }
        );

        let web_row = row(
            ResultKind::WebQuicklink,
            "quicklink:google",
            "Search Google: lumen",
            Some("javascript:alert(1)"),
            Some("Web"),
        );
        assert!(activate_result(&web_row, DefaultFileAction::Open, false).is_err());
    }

    #[test]
    fn phase3_result_kinds_and_context_actions_dispatch_cleanly() {
        let mut placeholder = row(
            ResultKind::File,
            "cloud-1",
            "Deck.pptx",
            Some(r"C:\Users\alice\OneDrive\Deck.pptx"),
            Some("PPTX"),
        );
        placeholder.availability = Some("placeholder".to_string());
        let ph_actions = build_context_actions(&placeholder, DefaultFileAction::Open);
        let ph_preview = ph_actions.iter().find(|a| a.id == "preview").unwrap();
        assert_eq!(ph_preview.label, "Sync & Preview");

        let snippet = row(
            ResultKind::Snippet,
            "snip-1",
            "Daily Standup",
            Some("snip-1"),
            Some("Snippet"),
        );
        assert_eq!(
            activate_result(&snippet, DefaultFileAction::Open, false).unwrap(),
            ActionOutcome::ActivateSnippet("snip-1".to_string())
        );
        assert_eq!(
            execute_action("activate_snippet", "snip-1").unwrap(),
            ActionOutcome::ActivateSnippet("snip-1".to_string())
        );
        let snip_ctx = build_context_actions(&snippet, DefaultFileAction::Open);
        assert_eq!(
            snip_ctx.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            vec![
                "activate_snippet",
                "copy_snippet",
                "toggle_snippet_pin",
                "manage_snippets",
            ]
        );
        assert_eq!(
            snip_ctx
                .iter()
                .find(|a| a.id == "copy_snippet")
                .and_then(|a| a.shortcut.as_deref()),
            Some("Shift+Enter")
        );

        let clip = row(
            ResultKind::ClipboardItem,
            "clip-9",
            "copied text",
            Some("copied text full"),
            Some("Clipboard"),
        );
        assert_eq!(
            activate_result(&clip, DefaultFileAction::Open, false).unwrap(),
            ActionOutcome::PasteClipboard {
                id: "clip-9".to_string(),
                text: "copied text full".to_string()
            }
        );
        let clip_ctx = build_context_actions(&clip, DefaultFileAction::Open);
        assert_eq!(
            clip_ctx.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            vec![
                "paste_clipboard",
                "copy_clipboard",
                "clipboard_save_snippet",
                "clipboard_toggle_pin",
                "clipboard_delete",
                "clipboard_clear",
            ]
        );
        assert_eq!(
            clip_ctx
                .iter()
                .find(|a| a.id == "copy_clipboard")
                .and_then(|a| a.shortcut.as_deref()),
            Some("Shift+Enter")
        );
        assert!(
            clip_ctx
                .iter()
                .find(|a| a.id == "clipboard_delete")
                .unwrap()
                .destructive
        );
        assert!(
            clip_ctx
                .iter()
                .find(|a| a.id == "clipboard_clear")
                .unwrap()
                .destructive
        );

        let bm = row(
            ResultKind::Bookmark,
            "bm-1",
            "Rust Book",
            Some("https://doc.rust-lang.org/book/"),
            Some("Bookmark"),
        );
        assert_eq!(
            activate_result(&bm, DefaultFileAction::Open, false).unwrap(),
            ActionOutcome::OpenUrl("https://doc.rust-lang.org/book/".to_string())
        );

        let bad_bm = row(
            ResultKind::Bookmark,
            "bm-bad",
            "Bad",
            Some("javascript:alert(1)"),
            Some("Bookmark"),
        );
        assert!(activate_result(&bad_bm, DefaultFileAction::Open, false).is_err());

        let win = row(
            ResultKind::WindowAction,
            "window:auto-tile-2-1",
            "Auto-Tile 2:1",
            Some("window:auto-tile-2-1"),
            Some("Window"),
        );
        assert_eq!(
            activate_result(&win, DefaultFileAction::Open, false).unwrap(),
            ActionOutcome::RunWindowCommand("window:auto-tile-2-1".to_string())
        );
        assert_eq!(
            execute_action("window:auto-tile-2-1", "window:auto-tile-2-1").unwrap(),
            ActionOutcome::RunWindowCommand("window:auto-tile-2-1".to_string())
        );

        let script = row(
            ResultKind::Script,
            r"script:C:\scripts\clean.ps1",
            "Clean",
            Some(r"script:C:\scripts\clean.ps1"),
            Some("Script"),
        );
        assert_eq!(
            activate_result(&script, DefaultFileAction::Open, false).unwrap(),
            ActionOutcome::RunScript(r"script:C:\scripts\clean.ps1".to_string())
        );
        assert_eq!(
            execute_action(r"script:C:\scripts\clean.ps1", "").unwrap(),
            ActionOutcome::RunScript(r"script:C:\scripts\clean.ps1".to_string())
        );

        let dict = row(
            ResultKind::Dictionary,
            "dict:cache",
            "cache",
            Some("cache — 缓存"),
            Some("Dict"),
        );
        assert!(
            build_context_actions(&dict, DefaultFileAction::Open)
                .iter()
                .any(|a| a.id == "copy_value")
        );
        assert_eq!(
            activate_result(&dict, DefaultFileAction::Open, false).unwrap(),
            ActionOutcome::CopyText {
                text: "cache — 缓存".to_string(),
                toast: "Copied: cache — 缓存".to_string(),
            }
        );

        let tr = row(
            ResultKind::Translation,
            "ai:translate",
            "Translate",
            Some("Hello world"),
            Some("AI · tr"),
        );
        assert_eq!(
            activate_result(&tr, DefaultFileAction::Open, false).unwrap(),
            ActionOutcome::RunAi {
                mode: "translate".to_string(),
                text: "Hello world".to_string(),
                target_lang: None
            }
        );
        assert!(
            build_context_actions(&tr, DefaultFileAction::Open)
                .iter()
                .any(|a| a.id == "run_ai_translate")
        );

        let qa = row(
            ResultKind::QuickAnswer,
            "ai:qa",
            "Ask AI",
            Some("What is Rust?"),
            Some("AI · qa"),
        );
        assert_eq!(
            activate_result(&qa, DefaultFileAction::Open, false).unwrap(),
            ActionOutcome::RunAi {
                mode: "qa".to_string(),
                text: "What is Rust?".to_string(),
                target_lang: None
            }
        );
        assert!(
            build_context_actions(&qa, DefaultFileAction::Open)
                .iter()
                .any(|a| a.id == "run_ai_qa")
        );

        let settings = row(
            ResultKind::Settings,
            "system:settings",
            "Settings",
            Some("system:settings"),
            Some("Settings"),
        );
        assert_eq!(
            activate_result(&settings, DefaultFileAction::Open, false).unwrap(),
            ActionOutcome::OpenSettings(None)
        );
        assert_eq!(
            execute_action("open_settings", "").unwrap(),
            ActionOutcome::OpenSettings(None)
        );

        let settings_ai = row(
            ResultKind::Settings,
            "open-settings:ai",
            "AI & Models",
            Some("open-settings:ai"),
            Some("IMG"),
        );
        assert_eq!(
            activate_result(&settings_ai, DefaultFileAction::Open, false).unwrap(),
            ActionOutcome::OpenSettings(Some("ai".to_string()))
        );
        assert_eq!(
            execute_action("open-settings:ai", "").unwrap(),
            ActionOutcome::OpenSettings(Some("ai".to_string()))
        );
        let settings_ai_ctx = build_context_actions(&settings_ai, DefaultFileAction::Open);
        assert_eq!(settings_ai_ctx[0].id, "open-settings:ai");
    }

    #[test]
    fn context_actions_localize_labels_when_chinese() {
        let file = row(
            ResultKind::File,
            "f1",
            "report.pdf",
            Some(r"C:\Users\alice\report.pdf"),
            Some("PDF"),
        );
        let file_zh = build_context_actions_localized(&file, DefaultFileAction::Open, true);
        assert_eq!(
            file_zh.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(),
            vec![
                "打开",
                "在文件夹中显示",
                "内嵌预览",
                "打开方式…",
                "在此处打开终端",
                "在 AI 工具中打开…",
                "在父目录中搜索",
                "复制文件",
                "复制路径",
                "复制名称"
            ]
        );

        let mut placeholder = file.clone();
        placeholder.availability = Some("placeholder".to_string());
        let ph_zh = build_context_actions_localized(&placeholder, DefaultFileAction::Open, true);
        assert_eq!(
            ph_zh.iter().find(|i| i.id == "preview").unwrap().label,
            "同步并预览"
        );

        let folder = row(
            ResultKind::File,
            "d1",
            "Docs",
            Some(r"C:\Users\alice\Docs"),
            Some("Folder"),
        );
        let folder_zh = build_context_actions_localized(&folder, DefaultFileAction::Open, true);
        assert!(folder_zh.iter().any(|i| i.label == "浏览文件夹"));
        assert!(folder_zh.iter().any(|i| i.label == "在此处打开终端"));
        assert!(folder_zh.iter().any(|i| i.label == "固定目录"));
        assert!(folder_zh.iter().any(|i| i.label == "在父目录中搜索"));
        assert!(folder_zh.iter().any(|i| i.label == "复制文件"));

        let desktop_app = row(
            ResultKind::App,
            "a1",
            "Code",
            Some(r"C:\Apps\Code.lnk"),
            Some("App"),
        );
        let app_zh = build_context_actions_localized(&desktop_app, DefaultFileAction::Open, true);
        assert_eq!(
            app_zh.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(),
            vec![
                "启动应用",
                "以管理员身份运行",
                "打开文件位置",
                "复制名称",
                "复制目标路径",
                "置顶应用",
            ]
        );
        let app_zh_pinned = build_context_actions_for_locale_with_pin(
            &desktop_app,
            DefaultFileAction::Open,
            "zh-Hans",
            true,
        );
        assert_eq!(
            app_zh_pinned.last().map(|i| i.id.as_str()),
            Some("unpin_app")
        );
        assert_eq!(
            app_zh_pinned.last().map(|i| i.label.as_str()),
            Some("取消置顶应用")
        );

        for (kind, id, expected_first) in [
            (ResultKind::Calculation, "calc", "复制结果"),
            (ResultKind::WebQuicklink, "web", "在浏览器中打开"),
            (ResultKind::QuickSwitchFolder, "qs", "打开文件夹"),
            (ResultKind::Snippet, "snip", "使用短语"),
            (ResultKind::ClipboardItem, "clip", "粘贴"),
            (ResultKind::Dictionary, "dict", "复制"),
            (ResultKind::Translation, "tr", "翻译"),
            (ResultKind::QuickAnswer, "qa", "询问 AI"),
            (ResultKind::Bookmark, "bm", "在浏览器中打开"),
            (ResultKind::Settings, "system:settings", "打开偏好设置"),
        ] {
            let sample = row(kind, id, "Title", Some("val"), None);
            let zh = build_context_actions_localized(&sample, DefaultFileAction::Open, true);
            assert_eq!(zh[0].label, expected_first, "kind={kind:?}");
        }
    }

    #[test]
    fn empty_trash_returns_off_borrow_effect_and_treats_e_unexpected_as_already_empty() {
        let trash_row = row(
            ResultKind::SystemAction,
            "system:empty_trash",
            "Empty Recycle Bin",
            Some("system:empty_trash"),
            Some("System"),
        );
        assert_eq!(
            activate_result(&trash_row, DefaultFileAction::Open, false).unwrap(),
            ActionOutcome::EmptyRecycleBin
        );
        assert_eq!(
            execute_action("system:empty_trash", "system:empty_trash").unwrap(),
            ActionOutcome::EmptyRecycleBin
        );
        assert_eq!(
            classify_empty_recycle_bin_hresult(0),
            Ok(RecycleBinOutcome::Emptied)
        );
        assert_eq!(
            classify_empty_recycle_bin_hresult(0x8000_FFFF_u32 as i32),
            Ok(RecycleBinOutcome::AlreadyEmpty)
        );
        assert_eq!(
            classify_empty_recycle_bin_hresult(0x8007_04C7_u32 as i32),
            Ok(RecycleBinOutcome::Cancelled)
        );
        assert!(classify_empty_recycle_bin_hresult(0x8007_0005_u32 as i32).is_err());
    }

    #[test]
    fn deferred_shell_actions_copy_shortcuts_and_command_hints_work_cross_platform() {
        let file = row(
            ResultKind::File,
            "f1",
            "Budget 2026.xlsx",
            Some(r"C:\Users\alice\Documents\Budget 2026.xlsx"),
            Some("XLSX"),
        );
        let file_actions = build_context_actions_localized(&file, DefaultFileAction::Open, true);
        assert_eq!(
            file_actions
                .iter()
                .find(|a| a.id == "copy_name")
                .and_then(|a| a.shortcut.as_deref()),
            Some("Ctrl+Shift+C")
        );
        assert_eq!(
            file_actions
                .iter()
                .find(|a| a.id == "copy_path")
                .and_then(|a| a.shortcut.as_deref()),
            Some("Ctrl+Alt+C")
        );

        let app = row(
            ResultKind::App,
            "app:code",
            "Visual Studio Code",
            Some(r"C:\Apps\Code.lnk"),
            Some("App"),
        );
        let app_actions = build_context_actions(&app, DefaultFileAction::Open);
        assert_eq!(
            app_actions
                .iter()
                .find(|a| a.id == "copy_name")
                .and_then(|a| a.shortcut.as_deref()),
            Some("Ctrl+Shift+C")
        );
        assert_eq!(
            app_actions
                .iter()
                .find(|a| a.id == "copy_path")
                .and_then(|a| a.shortcut.as_deref()),
            Some("Ctrl+Alt+C")
        );

        let qs = row(
            ResultKind::QuickSwitchFolder,
            "qs:docs",
            "Docs",
            Some(r"C:\Users\alice\Documents"),
            Some("Pinned"),
        );
        let qs_actions = build_context_actions(&qs, DefaultFileAction::Open);
        assert_eq!(
            qs_actions
                .iter()
                .find(|a| a.id == "copy_path")
                .and_then(|a| a.shortcut.as_deref()),
            Some("Ctrl+Alt+C")
        );

        // Primary and Ctrl+Enter activations defer OS/COM calls off the UI borrow.
        assert_eq!(
            activate_result(&file, DefaultFileAction::Open, false).unwrap(),
            ActionOutcome::DeferredShellAction {
                action_id: "open".to_string(),
                path: r"C:\Users\alice\Documents\Budget 2026.xlsx".to_string(),
            }
        );
        assert_eq!(
            activate_result(&file, DefaultFileAction::Open, true).unwrap(),
            ActionOutcome::DeferredShellAction {
                action_id: "reveal".to_string(),
                path: r"C:\Users\alice\Documents\Budget 2026.xlsx".to_string(),
            }
        );
        assert_eq!(
            activate_result(&app, DefaultFileAction::Open, false).unwrap(),
            ActionOutcome::DeferredShellAction {
                action_id: "launch_app".to_string(),
                path: r"C:\Apps\Code.lnk".to_string(),
            }
        );
        assert_eq!(
            activate_result(&app, DefaultFileAction::Open, true).unwrap(),
            ActionOutcome::DeferredShellAction {
                action_id: "open_location".to_string(),
                path: r"C:\Apps\Code.lnk".to_string(),
            }
        );
        assert_eq!(
            execute_action("open_terminal_here", r"C:\Users\alice\Documents").unwrap(),
            ActionOutcome::DeferredShellAction {
                action_id: "open_terminal_here".to_string(),
                path: r"C:\Users\alice\Documents".to_string(),
            }
        );
        assert_eq!(
            execute_action("open_in_ai:antigravity-app", r"C:\Users\alice\Documents").unwrap(),
            ActionOutcome::DeferredShellAction {
                action_id: "open_in_ai:antigravity-app".to_string(),
                path: r"C:\Users\alice\Documents".to_string(),
            }
        );
        assert_eq!(
            execute_action(
                "open_terminal",
                r"C:\Users\alice\Documents\Budget 2026.xlsx"
            )
            .unwrap(),
            ActionOutcome::DeferredShellAction {
                action_id: "open_terminal".to_string(),
                path: r"C:\Users\alice\Documents\Budget 2026.xlsx".to_string(),
            }
        );
        assert_eq!(
            execute_action("copy_file", r"C:\Users\alice\Documents\Budget 2026.xlsx").unwrap(),
            ActionOutcome::DeferredShellAction {
                action_id: "copy_file".to_string(),
                path: r"C:\Users\alice\Documents\Budget 2026.xlsx".to_string(),
            }
        );
        assert_eq!(
            execute_action("open_with", r"C:\Users\alice\Documents\Budget 2026.xlsx").unwrap(),
            ActionOutcome::DeferredShellAction {
                action_id: "open_with".to_string(),
                path: r"C:\Users\alice\Documents\Budget 2026.xlsx".to_string(),
            }
        );
        for sys_id in ["system:lock", "system:sleep", "system:mute"] {
            assert_eq!(
                execute_action(sys_id, sys_id).unwrap(),
                ActionOutcome::DeferredShellAction {
                    action_id: sys_id.to_string(),
                    path: String::new(),
                }
            );
        }

        // Copy actions return localized CopyText outcomes without blocking on Win32 clipboard.
        assert_eq!(
            execute_action_localized(
                "copy_name",
                r"C:\Users\alice\Documents\Budget 2026.xlsx",
                true
            )
            .unwrap(),
            ActionOutcome::CopyText {
                text: "Budget 2026.xlsx".to_string(),
                toast: "已复制：Budget 2026.xlsx".to_string(),
            }
        );
        assert_eq!(
            execute_action_localized("copy_path", r"C:\Users\alice\Documents", false).unwrap(),
            ActionOutcome::CopyText {
                text: r"C:\Users\alice\Documents".to_string(),
                toast: r"Copied: C:\Users\alice\Documents".to_string(),
            }
        );

        // CommandHint fills non-empty prefix and ignores shortcut legend rows (`path: None`).
        let hint = row(
            ResultKind::CommandHint,
            "hint:tr",
            "AI Translate",
            Some("tr "),
            Some("tr"),
        );
        assert_eq!(
            activate_result(&hint, DefaultFileAction::Open, false).unwrap(),
            ActionOutcome::FillQuery("tr ".to_string())
        );
        assert_eq!(
            execute_action("fill_query", "tr ").unwrap(),
            ActionOutcome::FillQuery("tr ".to_string())
        );

        let legend = row(
            ResultKind::CommandHint,
            "hint:shortcuts",
            "Shortcuts",
            None,
            Some("Keys"),
        );
        assert_eq!(
            activate_result(&legend, DefaultFileAction::Open, false).unwrap(),
            ActionOutcome::NoOp
        );
    }

    #[test]
    fn run_as_admin_context_actions_validation_and_8_locale_labels() {
        // Desktop PowerShell & cmd shortcuts expose Run as Administrator right after Launch App.
        let ps_app = row(
            ResultKind::App,
            "app:powershell",
            "Windows PowerShell",
            Some(
                r"C:\Users\alice\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Windows PowerShell\Windows PowerShell.lnk",
            ),
            Some("App"),
        );
        let ps_en = build_context_actions_for_locale(&ps_app, DefaultFileAction::Open, "en");
        assert_eq!(ps_en[0].id, "launch_app");
        assert_eq!(ps_en[1].id, "run_as_admin");
        assert_eq!(ps_en[1].label, "Run as Administrator");
        assert_eq!(ps_en[1].shortcut.as_deref(), Some("Ctrl+Shift+Enter"));

        let ps_zh = build_context_actions_for_locale(&ps_app, DefaultFileAction::Open, "zh-Hans");
        assert_eq!(ps_zh[1].label, "以管理员身份运行");
        let ps_ja = build_context_actions_for_locale(&ps_app, DefaultFileAction::Open, "ja");
        assert_eq!(ps_ja[1].label, "管理者として実行");
        let ps_de = build_context_actions_for_locale(&ps_app, DefaultFileAction::Open, "de");
        assert_eq!(ps_de[1].label, "Als Administrator ausführen");

        // Windows Terminal packaged app maps cleanly to `wt.exe` alias and supports Run as Administrator.
        let wt_app = row(
            ResultKind::App,
            "app:wt",
            "Windows Terminal",
            Some(r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App"),
            Some("App"),
        );
        assert!(supports_run_as_admin(&wt_app));
        assert_eq!(
            elevatable_uwp_alias(wt_app.path.as_deref().unwrap()),
            Some("wt.exe")
        );
        assert_eq!(
            execute_action("run_as_admin", wt_app.path.as_deref().unwrap()).unwrap(),
            ActionOutcome::DeferredShellAction {
                action_id: "run_as_admin".to_string(),
                path: r"shell:AppsFolder\Microsoft.WindowsTerminal_8wekyb3d8bbwe!App".to_string(),
            }
        );

        // Ordinary UWP apps (e.g. Calculator) and ClickOnce `.appref-ms` apps are excluded and rejected.
        let calc_app = row(
            ResultKind::App,
            "app:calc",
            "Calculator",
            Some(r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"),
            Some("App"),
        );
        assert!(!supports_run_as_admin(&calc_app));
        assert!(execute_action("run_as_admin", calc_app.path.as_deref().unwrap()).is_err());

        let clickonce_app = row(
            ResultKind::App,
            "app:clickonce",
            "ClickOnce App",
            Some(
                r"C:\Users\alice\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Tool.appref-ms",
            ),
            Some("App"),
        );
        assert!(!supports_run_as_admin(&clickonce_app));
        assert!(execute_action("run_as_admin", clickonce_app.path.as_deref().unwrap()).is_err());

        // Resident executables & scripts (.exe/.bat/.cmd/.ps1/.msi/.lnk) support Run as Administrator.
        for path in [
            r"C:\Windows\System32\cmd.exe",
            r"C:\Scripts\deploy.ps1",
            r"C:\Tools\setup.msi",
            r"C:\Tools\run.bat",
            r"C:\Tools\run.cmd",
        ] {
            let f = row(ResultKind::File, path, "bin", Some(path), Some("File"));
            assert!(supports_run_as_admin(&f), "expected elevatable: {path}");
            assert_eq!(
                execute_action("run_as_admin", path).unwrap(),
                ActionOutcome::DeferredShellAction {
                    action_id: "run_as_admin".to_string(),
                    path: path.to_string(),
                }
            );
        }

        // Documents, folders, URLs, and online-only cloud placeholders MUST NOT expose or allow Run as Administrator.
        let pdf = row(
            ResultKind::File,
            r"C:\Docs\contract.pdf",
            "contract.pdf",
            Some(r"C:\Docs\contract.pdf"),
            Some("Document"),
        );
        assert!(!supports_run_as_admin(&pdf));
        assert!(execute_action("run_as_admin", r"C:\Docs\contract.pdf").is_err());

        let folder = row(
            ResultKind::File,
            r"C:\Docs",
            "Docs",
            Some(r"C:\Docs"),
            Some("Folder"),
        );
        assert!(!supports_run_as_admin(&folder));
        assert!(execute_action("run_as_admin", "https://example.com/a.exe").is_err());

        let mut cloud_exe = row(
            ResultKind::File,
            r"C:\OneDrive\installer.exe",
            "installer.exe",
            Some(r"C:\OneDrive\installer.exe"),
            Some("File"),
        );
        cloud_exe.availability = Some("placeholder".to_string());
        assert!(!supports_run_as_admin(&cloud_exe));
        assert!(
            !build_context_actions(&cloud_exe, DefaultFileAction::Open)
                .iter()
                .any(|a| a.id == "run_as_admin")
        );
    }
}
