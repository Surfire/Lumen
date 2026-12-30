use super::smoke::{SmokeMockDialog, build_minimal_png, create_smoke_temp_dir, run_smoke_with};
use super::*;
use crate::protocol::DefaultFileAction;

fn make_host_core(temp: &Path) -> HostCore {
    let db = temp.join("test.sqlite");
    let engine = EngineHandle::open(&db).unwrap();
    let mut settings = WinSettings::default();
    settings.quick_switch_folders.push(QuickSwitchFolder {
        path: temp.display().to_string(),
        name: "TempRoot".to_string(),
        pinned: true,
    });
    HostCore::new(
        engine,
        AppCatalog::default(),
        settings,
        temp.join("settings.json"),
        Box::new(SmokeMockDialog::default()),
        true,
        "zh-CN".to_string(),
    )
}

#[test]
fn compute_panel_window_rect_scales_and_clamps_to_work_area() {
    let rect = compute_panel_window_rect((100, 40, 2020, 1120), (680, 400), 144);
    // 680 * 1.5 = 1020; 400 * 1.5 = 600
    assert_eq!(rect.2, 1020);
    assert_eq!(rect.3, 600);
    assert_eq!(rect.0, 100 + (1920 - 1020) / 2);
    assert!(rect.1 >= 40 && rect.1 + rect.3 <= 1120);
}

#[test]
fn host_core_handles_all_ui_to_host_transitions() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);

    let show_effects = core.prepare_for_show();
    assert!(show_effects.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::StateUpdate {
            panel_mode,
            file_dialog_banner: Some(_),
            results,
            ..
        }) if panel_mode == "quick_switch" && !results.is_empty()
    )));

    let moved = core.handle_ui_message(UiToHost::MoveSelection { delta: 1 });
    assert!(
        moved
            .iter()
            .any(|e| matches!(e, HostEffect::PushSelectionUpdate(0)))
    );
    assert!(
        !moved
            .iter()
            .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::StateUpdate { .. })))
    );

    let inline = core.handle_ui_message(UiToHost::ToggleInlinePreview);
    assert!(inline.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { .. })
    )));
    let sheet = core.handle_ui_message(UiToHost::PreviewSheetSelect { index: 1 });
    assert!(sheet.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { .. })
    )));
    let close_inline = core.handle_ui_message(UiToHost::ToggleInlinePreview);
    assert!(close_inline.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
            state: PreviewUiState::Hidden
        })
    )));

    let _ = core.handle_ui_message(UiToHost::OpenFloatingPreview);
    let close_float = core.handle_ui_message(UiToHost::CloseFloatingPreview);
    assert!(
        close_float
            .iter()
            .any(|e| matches!(e, HostEffect::HideFloatingPreview))
    );

    let ctx = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "scope_into".to_string(),
        path: temp.0.display().to_string(),
    });
    assert!(ctx.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::StateUpdate { scope_stack, .. }) if scope_stack.len() == 1
    )));

    let _ = core.handle_ui_message(UiToHost::ToggleContextMenu);
    let query = core.handle_ui_message(UiToHost::QueryChanged {
        query: "budget".to_string(),
        scope_stack: Vec::new(),
        mode: Some("name".to_string()),
        query_gen: 0,
    });
    assert!(query.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::ResultsUpdate { query, .. }) if query == "budget"
    )));

    let ready = core.handle_ui_message(UiToHost::Ready);
    assert!(ready.iter().any(|e| matches!(e, HostEffect::ResizePanel)));

    let push = core.handle_ui_message(UiToHost::PushFolderScope {
        path: temp.0.display().to_string(),
        name: "Smoke".to_string(),
    });
    assert!(push.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::StateUpdate { scope_stack, .. }) if scope_stack.len() == 1
    )));

    let pop = core.handle_ui_message(UiToHost::PopFolderScope);
    assert!(pop.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::StateUpdate { scope_stack, .. }) if scope_stack.is_empty()
    )));

    core.handle_ui_message(UiToHost::ImeComposition { active: true });
    assert!(core.ime_composing());
    core.handle_ui_message(UiToHost::ImeComposition { active: false });
    assert!(!core.ime_composing());

    let alias_effects = core.handle_ui_message(UiToHost::SetFolderAlias {
        alias: "docs".to_string(),
        path: temp.0.display().to_string(),
    });
    assert!(alias_effects.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast {
            is_error: false,
            ..
        })
    )));
    assert!(core.settings.folder_aliases.contains_key("docs"));

    core.handle_ui_message(UiToHost::RemoveFolderAlias {
        alias: "docs".to_string(),
    });
    assert!(!core.settings.folder_aliases.contains_key("docs"));

    let hotkey_effects = core.handle_ui_message(UiToHost::SetHotKey {
        modifiers: 0x0006,
        vk: 0x20,
        double_tap: None,
    });
    assert!(hotkey_effects.iter().any(|e| matches!(
        e,
        HostEffect::RebindHotKey(cfg) if cfg.modifiers == 0x0006 && cfg.vk == 0x20
    )));

    let action_effects = core.handle_ui_message(UiToHost::SetDefaultFileAction {
        action: DefaultFileAction::Reveal,
    });
    assert!(action_effects.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::StateUpdate {
            default_file_action: DefaultFileAction::Reveal,
            ..
        })
    )));

    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: String::new(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 0,
    });
    let activate_qs = core.handle_ui_message(UiToHost::Activate {
        index: 0,
        alternate: false,
        expected_id: None,
        results_gen: None,
    });
    assert!(
        activate_qs
            .iter()
            .any(|e| matches!(e, HostEffect::HidePanel))
    );

    let _ = core.prepare_for_show();
    let qs_select = core.handle_ui_message(UiToHost::QuickSwitchSelect {
        path: temp.0.display().to_string(),
        is_dir: true,
    });
    assert!(qs_select.iter().any(|e| matches!(e, HostEffect::HidePanel)));

    let _ = core.prepare_for_show();
    let dismiss_qs = core.handle_ui_message(UiToHost::QuickSwitchDismiss);
    assert!(dismiss_qs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::StateUpdate {
            file_dialog_banner: None,
            ..
        })
    )));

    let close = core.handle_ui_message(UiToHost::ClosePanel);
    assert!(close.iter().any(|e| matches!(e, HostEffect::HidePanel)));
}

#[test]
fn smoke_handles_onedrive_sample_without_mutation() {
    let temp = create_smoke_temp_dir().unwrap();
    let sample = temp.0.join("cloud-placeholder.txt");
    fs::write(&sample, b"placeholder-stub-bytes").unwrap();
    run_smoke_with(Some(&sample), false).expect("smoke with sample path succeeds");
}

#[test]
fn merge_quick_switch_folders_dedupes_case_insensitively() {
    let pinned = vec![
        QuickSwitchFolder {
            path: r"C:\Users\Alice\Docs\".to_string(),
            name: "Docs".to_string(),
            pinned: true,
        },
        QuickSwitchFolder {
            path: r"C:\".to_string(),
            name: "C:".to_string(),
            pinned: true,
        },
    ];
    let explorer = vec![
        QuickSwitchFolder {
            path: r"c:\users\alice\docs".to_string(),
            name: "docs".to_string(),
            pinned: false,
        },
        QuickSwitchFolder {
            path: r"c:\".to_string(),
            name: "C:".to_string(),
            pinned: false,
        },
        QuickSwitchFolder {
            path: r"C:\Users\Alice\Downloads".to_string(),
            name: "Downloads".to_string(),
            pinned: false,
        },
    ];
    let merged = merge_quick_switch_folders(&pinned, explorer);
    assert_eq!(merged.len(), 3);
    assert_eq!(merged[0].name, "Docs");
    assert!(merged[0].pinned);
    assert_eq!(merged[1].path, r"C:\");
    assert_eq!(merged[2].name, "Downloads");
    assert!(!merged[2].pinned);
}

#[test]
fn phase3_host_core_settings_theme_locale_and_ai_secrets() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);

    let open_eff = core.handle_ui_message(UiToHost::OpenSettings {
        tab: Some("ai".to_string()),
    });
    assert!(open_eff.iter().any(|e| matches!(e, HostEffect::HidePanel)));
    assert!(open_eff.iter().any(|e| matches!(
        e,
        HostEffect::OpenSettingsWindow(Some(t)) if t == "ai"
    )));

    let dark_eff = core.handle_ui_message(UiToHost::SetThemeMode {
        mode: "dark".to_string(),
    });
    assert!(
        dark_eff
            .iter()
            .any(|e| matches!(e, HostEffect::UpdateTheme(true)))
    );
    let light_eff = core.handle_ui_message(UiToHost::SetThemeMode {
        mode: "light".to_string(),
    });
    assert!(
        light_eff
            .iter()
            .any(|e| matches!(e, HostEffect::UpdateTheme(false)))
    );
    let sys_eff = core.handle_ui_message(UiToHost::SetThemeMode {
        mode: "system".to_string(),
    });
    assert!(
        sys_eff
            .iter()
            .any(|e| matches!(e, HostEffect::UpdateTheme(true)))
    );

    let zh_eff = core.handle_ui_message(UiToHost::SetLocale {
        locale: Some("en-US".to_string()),
    });
    assert!(zh_eff.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::StateUpdate { locale, .. }) if locale == "en-US"
    )));
    assert!(
        zh_eff
            .iter()
            .any(|e| matches!(e, HostEffect::UpdateLocale(false)))
    );
    assert_eq!(settings_window_title(false), "Lumen Settings");
    let auto_eff = core.handle_ui_message(UiToHost::SetLocale { locale: None });
    assert!(auto_eff.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::StateUpdate { locale, .. }) if locale == "zh-CN"
    )));
    assert!(
        auto_eff
            .iter()
            .any(|e| matches!(e, HostEffect::UpdateLocale(true)))
    );
    assert_eq!(settings_window_title(true), "Lumen 偏好设置");

    let save_ai_eff = core.handle_ui_message(UiToHost::SaveAiProvider {
        id: Some("p-test".to_string()),
        name: "Test Provider".to_string(),
        base_url: "https://api.example.com/v1".to_string(),
        model: "gpt-test".to_string(),
        api_format: Some("anthropic_messages".to_string()),
        api_key: Some("sk-secret-key-999".to_string()),
        clear_api_key: false,
        set_active: true,
    });
    assert!(save_ai_eff.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                if s.ai_providers.iter().any(|p| p.id == "p-test" && p.has_api_key && p.api_format == "anthropic_messages")
        )));
    let raw_settings = fs::read_to_string(temp.0.join("settings.json")).unwrap();
    assert!(!raw_settings.contains("sk-secret-key-999"));

    let del_ai_eff = core.handle_ui_message(UiToHost::DeleteAiProvider {
        id: "p-test".to_string(),
    });
    assert!(del_ai_eff.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
            if !s.ai_providers.iter().any(|p| p.id == "p-test")
    )));
}

#[test]
fn phase3_host_core_clipboard_and_snippets_lifecycle() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);

    let cfg_eff = core.handle_ui_message(UiToHost::SetClipboardConfig {
        enabled: true,
        limit: 25,
    });
    assert!(cfg_eff.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s)) if s.clipboard_limit == 25
    )));

    let ignored_eff = core.handle_ui_message(UiToHost::SetClipboardIgnoredApps {
        apps: vec![
            r"C:\Program Files\1Password\1Password.EXE".to_string(),
            "1password".to_string(),
            "KeePassXC.exe".to_string(),
        ],
    });
    assert!(ignored_eff.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
            if s.clipboard_ignored_apps == vec!["1password".to_string(), "keepassxc".to_string()]
    )));
    assert_eq!(
        core.settings().clipboard_ignored_apps,
        vec!["1password".to_string(), "keepassxc".to_string()]
    );

    core.record_system_clipboard_change(
        101,
        false,
        Some("alpha item".to_string()),
        Some("Notepad".to_string()),
    );
    core.record_system_clipboard_change(
        102,
        false,
        Some("beta item".to_string()),
        Some("Terminal".to_string()),
    );
    let cb_ids: Vec<String> = core
        .clipboard
        .search("", 10)
        .into_iter()
        .map(|c| c.id)
        .collect();
    assert_eq!(cb_ids.len(), 2);
    let first_id = cb_ids[0].clone();
    let second_id = cb_ids[1].clone();

    let _ = core.handle_ui_message(UiToHost::ClipboardAction {
        id: Some(first_id.clone()),
        action: "pin".to_string(),
    });
    assert!(
        core.clipboard
            .search("", 10)
            .into_iter()
            .find(|c| c.id == first_id)
            .is_some_and(|c| c.pinned)
    );

    let _ = core.handle_ui_message(UiToHost::ClipboardAction {
        id: Some(first_id.clone()),
        action: "toggle_pin".to_string(),
    });
    assert!(
        core.clipboard
            .search("", 10)
            .into_iter()
            .find(|c| c.id == first_id)
            .is_some_and(|c| !c.pinned)
    );

    let _ = core.handle_ui_message(UiToHost::ClipboardAction {
        id: Some(first_id.clone()),
        action: "pin".to_string(),
    });
    let _ = core.handle_ui_message(UiToHost::ClipboardAction {
        id: Some(second_id.clone()),
        action: "unpin".to_string(),
    });
    let copy_eff = core.handle_ui_message(UiToHost::ClipboardAction {
        id: Some(first_id.clone()),
        action: "copy".to_string(),
    });
    assert!(
        copy_eff
            .iter()
            .any(|e| matches!(e, HostEffect::CopyText { .. }))
    );
    let paste_eff = core.handle_ui_message(UiToHost::ClipboardAction {
        id: Some(first_id.clone()),
        action: "paste".to_string(),
    });
    assert!(
        paste_eff
            .iter()
            .any(|e| matches!(e, HostEffect::PasteText { .. }))
    );

    let _ = core.handle_ui_message(UiToHost::ClipboardAction {
        id: None,
        action: "clear_unpinned".to_string(),
    });
    assert_eq!(core.clipboard.search("", 10).len(), 1);

    let _ = core.handle_ui_message(UiToHost::ClipboardAction {
        id: Some(first_id.clone()),
        action: "delete".to_string(),
    });
    assert!(core.clipboard.search("", 10).is_empty());

    core.record_system_clipboard_change(103, false, Some("gamma item".to_string()), None);
    let _ = core.handle_ui_message(UiToHost::ClipboardAction {
        id: None,
        action: "clear_all".to_string(),
    });
    assert!(core.clipboard.search("", 10).is_empty());

    let save_snip = core.handle_ui_message(UiToHost::SaveSnippet {
        id: None,
        title: "Greet".to_string(),
        alias: "!hi".to_string(),
        content: "Hello {{clipboard}}".to_string(),
        pinned_to_home: false,
    });
    let snip_id = save_snip
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s)) => {
                s.snippets.first().map(|sn| sn.id.clone())
            }
            _ => None,
        })
        .unwrap();
    let _ = core.handle_ui_message(UiToHost::ToggleSnippetPin {
        id: snip_id.clone(),
    });
    assert!(
        core.snippets
            .all_views()
            .into_iter()
            .find(|s| s.id == snip_id)
            .is_some_and(|s| s.pinned_to_home)
    );
    let act_eff = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "activate_snippet".to_string(),
        path: snip_id.clone(),
    });
    assert!(
        act_eff
            .iter()
            .any(|e| matches!(e, HostEffect::PasteText { .. }))
    );
    let _ = core.handle_ui_message(UiToHost::DeleteSnippet {
        id: snip_id.clone(),
    });
    assert!(core.snippets.all_views().is_empty());
}

#[test]
fn phase3_host_core_hydration_ai_scripts_and_window_commands() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);

    let cloud_stub = temp.0.join("cloud-doc.txt");
    fs::write(&cloud_stub, b"preview body").unwrap();
    let hyd_eff = core.begin_preview_hydration(
        "cloud-doc.txt".to_string(),
        cloud_stub.display().to_string(),
        "OneDrive".to_string(),
        true,
    );
    assert!(
        hyd_eff
            .iter()
            .any(|e| matches!(e, HostEffect::StartPreviewHydration { floating: true, .. }))
    );
    let cancel_eff = core.handle_ui_message(UiToHost::CancelPreviewHydration);
    assert!(cancel_eff.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
            state: PreviewUiState::Placeholder { .. }
        })
    )));

    core.handle_ui_message(UiToHost::QueryChanged {
        query: "win ".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 0,
    });
    let move_eff = core.handle_ui_message(UiToHost::MoveSelection { delta: 1 });
    assert!(
        !move_eff
            .iter()
            .any(|e| matches!(e, HostEffect::StartPreviewHydration { .. }))
    );

    let ai_req = core.handle_ui_message(UiToHost::RunAiPrompt {
        mode: "translate".to_string(),
        text: "Hello".to_string(),
        target_lang: Some("japanese".to_string()),
    });
    assert!(ai_req.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::AiStreamUpdate(_)) | HostEffect::StartAiPrompt { .. }
    )));
    let ai_cancel = core.handle_ui_message(UiToHost::CancelAiPrompt);
    assert!(
        ai_cancel
            .iter()
            .any(|e| matches!(e, HostEffect::ResizePanel))
    );

    let script_dir = temp.0.join("scripts");
    fs::create_dir_all(&script_dir).unwrap();
    let script_file = script_dir.join("hello.bat");
    fs::write(
        &script_file,
        "@echo off\r\nrem @lumen.title Hello Batch\r\necho hi-script\r\n",
    )
    .unwrap();
    let sc_cfg = core.handle_ui_message(UiToHost::SetScriptsConfig {
        enabled: true,
        folder: Some(script_dir.display().to_string()),
    });
    assert!(sc_cfg.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s)) if !s.scripts.is_empty()
    )));
    let refresh_eff = core.handle_ui_message(UiToHost::RefreshScripts);
    let script_id = refresh_eff
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s)) => {
                s.scripts.first().map(|sc| sc.id.clone())
            }
            _ => None,
        })
        .unwrap();
    let run_sc = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: script_id.clone(),
        path: script_id.clone(),
    });
    assert!(run_sc.iter().any(|e| matches!(
        e,
        HostEffect::RunScript { entry, .. } if entry.id == script_id
    )));

    let win_eff = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "window:left-half".to_string(),
        path: "window:left-half".to_string(),
    });
    assert!(win_eff.iter().any(|e| matches!(
        e,
        HostEffect::ExecuteWindowCommand { cmd_id, .. } if cmd_id == "window:left-half"
    )));

    let all_cmds = [
        "window:left-half",
        "window:right-half",
        "window:top-half",
        "window:bottom-half",
        "window:top-third",
        "window:middle-third",
        "window:bottom-third",
        "window:top-two-thirds",
        "window:bottom-two-thirds",
        "window:maximize",
        "window:center",
        "window:almost-maximize",
        "window:next-display",
        "window:previous-display",
        "window:restore",
        "window:auto-tile",
        "window:auto-tile-2-1",
        "window:auto-tile-1-2-1",
    ];
    for id in all_cmds {
        let parsed = parse_window_command_id(id)
            .unwrap_or_else(|| panic!("expected parse_window_command_id({id}) to succeed"));
        assert_eq!(parsed.id(), id);
    }
}

#[test]
fn phase4_host_core_gemma_mft_ocr_and_updater_transitions() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);

    // Snapshot defaults on Phase 4 fields.
    let snap_eff = core.handle_ui_message(UiToHost::RequestSettingsSnapshot);
    let initial_snap = snap_eff
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s)) => Some(s.as_ref()),
            _ => None,
        })
        .unwrap();
    assert_eq!(initial_snap.app_version, env!("CARGO_PKG_VERSION"));
    assert!(initial_snap.mft_acceleration_enabled);
    assert!(!initial_snap.gemma_semantic_enabled);
    assert!(initial_snap.auto_check_updates);
    assert_eq!(initial_snap.update_status.state, "idle");
    assert!(!initial_snap.gemma_status.recommended_backend.is_empty());

    // MFT + Gemma semantic toggles persist and reflect in snapshots.
    let mft_eff = core.handle_ui_message(UiToHost::SetMftAcceleration { enabled: true });
    assert!(mft_eff.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
            if s.mft_acceleration_enabled && s.mft_status.enabled
    )));
    let sem_eff = core.handle_ui_message(UiToHost::SetGemmaSemanticEnabled { enabled: true });
    assert!(sem_eff.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s)) if s.gemma_semantic_enabled
    )));

    // RefreshGemmaStatus & OpenGemmaDir
    let refresh_eff = core.handle_ui_message(UiToHost::RefreshGemmaStatus);
    assert!(
        refresh_eff
            .iter()
            .any(|e| matches!(e, HostEffect::SendToSettings(HostToUi::SettingsSnapshot(_))))
    );
    let open_dir_eff = core.handle_ui_message(UiToHost::OpenGemmaDir);
    assert!(
        open_dir_eff
            .iter()
            .any(|e| matches!(e, HostEffect::OpenGemmaDir(_)))
    );

    // Gemma download start -> progress -> cancel -> finish state transitions.
    let dl_eff = core.handle_ui_message(UiToHost::DownloadGemmaAssets {
        include_projector: true,
    });
    let dl_cancel = dl_eff
        .iter()
        .find_map(|e| match e {
            HostEffect::StartGemmaDownload {
                include_projector: true,
                mirror: _,
                cancel,
            } => Some(Arc::clone(cancel)),
            _ => None,
        })
        .expect("expected StartGemmaDownload effect");
    let prog_eff =
        core.handle_gemma_download_progress(Some(45), "Downloading text model".to_string());
    assert!(prog_eff.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
            if s.gemma_status.downloading && s.gemma_status.download_progress_pct == Some(45)
    )));
    let _ = core.handle_ui_message(UiToHost::CancelGemmaDownload);
    assert!(dl_cancel.load(Ordering::Acquire));
    let done_eff = core.handle_gemma_download_finished(Err("cancelled".into()), true);
    assert!(done_eff.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
            if !s.gemma_status.downloading && s.gemma_status.download_progress_pct.is_none()
    )));

    // Gemma index start -> finish state transitions.
    let idx_eff = core.handle_ui_message(UiToHost::TriggerGemmaIndex);
    assert!(
        idx_eff
            .iter()
            .any(|e| matches!(e, HostEffect::TriggerGemmaIndex))
    );
    let idx_done = core.handle_gemma_index_finished(Ok((12, 4)));
    assert!(idx_done.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
            if !s.gemma_status.indexing
                && s.gemma_status
                    .status_message
                    .as_deref()
                    .is_some_and(|m| m.contains("12"))
    )));

    // Updater state machine: unverified launch blocked -> check -> download -> verified launch.
    let blocked_launch = core.handle_ui_message(UiToHost::LaunchVerifiedUpdate);
    assert!(blocked_launch.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
    )));
    let check_eff = core.handle_ui_message(UiToHost::CheckForUpdates);
    assert!(
        check_eff
            .iter()
            .any(|e| matches!(e, HostEffect::CheckForUpdates))
    );

    let fake_installer = temp.0.join("Lumen-Setup-1.1.0.exe");
    fs::write(&fake_installer, b"installer").unwrap();
    let sha = "a".repeat(64);
    let manifest = WindowsReleaseManifest {
        version: "1.1.0".to_string(),
        build: "1100".to_string(),
        url: "https://github.com/Surfire/Lumen/releases/download/v1.1.0/Lumen-Setup-1.1.0.exe"
            .to_string(),
        sha256: sha.clone(),
        size: 9,
        notes: "Release notes".to_string(),
        portable: None,
    };
    let avail_eff = core.handle_update_check_completed(UpdateCheckOutcome::Available(manifest));
    assert!(avail_eff.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
            if s.update_status.state == "available"
                && s.update_status.latest_version.as_deref() == Some("1.1.0")
    )));

    let dl_upd = core.handle_ui_message(UiToHost::DownloadVerifiedUpdate);
    assert!(dl_upd.iter().any(|e| matches!(
        e,
        HostEffect::DownloadVerifiedUpdate { dest_dir, .. } if dest_dir.ends_with("Updates")
    )));
    let dl_done = core.handle_update_download_completed(Ok(fake_installer.clone()));
    assert!(dl_done.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
            if s.update_status.state == "downloaded" && s.update_status.sha256_verified
    )));
    let launch_ok = core.handle_ui_message(UiToHost::LaunchVerifiedUpdate);
    assert!(launch_ok.iter().any(|e| matches!(
        e,
        HostEffect::LaunchVerifiedUpdate { path, expected_sha256 }
            if *path == fake_installer && *expected_sha256 == sha
    )));

    let rel_eff = core.handle_ui_message(UiToHost::OpenReleasesPage);
    assert!(rel_eff.iter().any(|e| matches!(
        e,
        HostEffect::OpenUrl(url) if url == RELEASES_PAGE_URL
    )));
}

#[test]
fn windows_uat_regressions_cover_hotkey_quick_switch_shell_filter_and_context_l10n() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);

    // 1. SetHotKey updates SettingsSnapshot immediately BEFORE RebindHotKey runs and rejects invalid hotkeys.
    let invalid = core.handle_ui_message(UiToHost::SetHotKey {
        modifiers: 0,
        vk: b'K' as u32,
        double_tap: None,
    });
    assert!(invalid.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
    )));
    assert!(
        !invalid
            .iter()
            .any(|e| matches!(e, HostEffect::RebindHotKey(_)))
    );

    let valid = core.handle_ui_message(UiToHost::SetHotKey {
        modifiers: 0x0002,
        vk: 0x20,
        double_tap: None,
    });
    let snap_pos = valid
        .iter()
        .position(|e| {
            matches!(
                e,
                HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                    if s.hotkey_modifiers == 0x0002
                        && s.hotkey_vk == 0x20
                        && s.hotkey_status.as_ref().is_some_and(|st| st.shortcut == "Ctrl+Space")
            )
        })
        .expect("SetHotKey must push updated SettingsSnapshot with Ctrl+Space");
    let rebind_pos = valid
        .iter()
        .position(|e| {
            matches!(
                e,
                HostEffect::RebindHotKey(cfg) if cfg.modifiers == 0x0002 && cfg.vk == 0x20
            )
        })
        .expect("SetHotKey must emit RebindHotKey");
    assert!(
        snap_pos < rebind_pos,
        "SettingsSnapshot must precede RebindHotKey so live registration has the final say"
    );

    // 1b. Standalone Win / RWin single-key wake hotkey & recording lifecycle.
    let rec_start = core.handle_ui_message(UiToHost::SetHotKeyRecording { active: true });
    assert!(
        rec_start
            .iter()
            .any(|e| matches!(e, HostEffect::SetHotKeyRecording(true))),
        "SetHotKeyRecording(true) must emit host recording hook effect"
    );
    assert!(
        core.handle_ui_message(UiToHost::SetHotKeyRecording { active: true })
            .is_empty(),
        "duplicate SetHotKeyRecording(true) must be idempotent"
    );

    let bare_win = core.handle_ui_message(UiToHost::SetHotKey {
        modifiers: 0,
        vk: crate::hotkey::VK_LWIN,
        double_tap: None,
    });
    assert!(
        bare_win.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                if s.hotkey_modifiers == 0
                    && s.hotkey_vk == crate::hotkey::VK_LWIN
                    && !s.hotkey_recording
                    && s.hotkey_status.as_ref().is_some_and(|st| st.shortcut == "Win")
        )),
        "standalone Win key must persist, clear hotkey_recording, and format as Win"
    );
    assert!(
        bare_win.iter().any(|e| matches!(
            e,
            HostEffect::RebindHotKey(cfg)
                if cfg.modifiers == 0 && cfg.vk == crate::hotkey::VK_LWIN && cfg.is_standalone_win_key()
        )),
        "standalone Win key must emit RebindHotKey"
    );

    let bare_rwin = core.handle_ui_message(UiToHost::SetHotKey {
        modifiers: 0,
        vk: crate::hotkey::VK_RWIN,
        double_tap: None,
    });
    assert!(
        bare_rwin.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                if s.hotkey_modifiers == 0
                    && s.hotkey_vk == crate::hotkey::VK_RWIN
                    && s.hotkey_status.as_ref().is_some_and(|st| st.shortcut == "RWin")
        )),
        "standalone Right Win key must format as RWin"
    );

    let invalid_mod_win = core.handle_ui_message(UiToHost::SetHotKey {
        modifiers: 0x0002,
        vk: crate::hotkey::VK_LWIN,
        double_tap: None,
    });
    assert!(
        invalid_mod_win.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
        )),
        "Ctrl+LWin as key must be rejected"
    );

    // Canceling recording emits SetHotKeyRecording(false) once and becomes idempotent.
    let _ = core.handle_ui_message(UiToHost::SetHotKeyRecording { active: true });
    let rec_stop = core.handle_ui_message(UiToHost::SetHotKeyRecording { active: false });
    assert!(
        rec_stop
            .iter()
            .any(|e| matches!(e, HostEffect::SetHotKeyRecording(false)))
    );
    assert!(
        core.handle_ui_message(UiToHost::SetHotKeyRecording { active: false })
            .is_empty()
    );

    // 2. Shell/taskbar/tray classes are filtered so tray clicks preserve previous user window.
    for shell_cls in [
        "Shell_TrayWnd",
        "Shell_SecondaryTrayWnd",
        "NotifyIconOverflowWindow",
        "TopLevelWindowForOverflowXamlIsland",
        "Progman",
        "WorkerW",
        "#32768",
    ] {
        assert!(
            is_ignored_shell_window_class(shell_cls),
            "expected ignored shell class {shell_cls}"
        );
    }
    for app_cls in [
        "#32770",
        "Chrome_WidgetWin_1",
        "Notepad",
        "ApplicationFrameWindow",
    ] {
        assert!(
            !is_ignored_shell_window_class(app_cls),
            "unexpectedly ignored app class {app_cls}"
        );
    }

    // 3. QuickSwitchSelect transfers dialog focus while Lumen still holds foreground lock, then hides Lumen.
    let _ = core.prepare_for_show();
    let qs = core.handle_ui_message(UiToHost::QuickSwitchSelect {
        path: temp.0.display().to_string(),
        is_dir: true,
    });
    let exec_pos = qs
        .iter()
        .position(|e| matches!(e, HostEffect::ExecuteQuickSwitch { .. }))
        .expect("QuickSwitchSelect must emit ExecuteQuickSwitch");
    let hide_pos = qs
        .iter()
        .position(|e| matches!(e, HostEffect::HidePanel))
        .expect("QuickSwitchSelect must emit HidePanel");
    assert!(
        exec_pos < hide_pos,
        "ExecuteQuickSwitch must hand off foreground lock BEFORE trailing HidePanel"
    );

    // 4. Ctrl+K context menu uses localized Chinese labels when locale is zh-CN.
    let _ = core.handle_ui_message(UiToHost::SetLocale {
        locale: Some("zh-CN".to_string()),
    });
    core.results = vec![ResultRow {
        id: "f-zh".to_string(),
        title: "note.txt".to_string(),
        subtitle: r"C:\Users\alice\note.txt".to_string(),
        path: Some(r"C:\Users\alice\note.txt".to_string()),
        kind: ResultKind::File,
        availability: Some("local".to_string()),
        category_badge: Some("TXT".to_string()),
        icon_data_uri: None,
        symbol: None,
        snippet: None,
        pdf_page: None,
        has_preview: true,
        highlight_ranges: Vec::new(),
        mtime: None,
        size_bytes: None,
    }];
    core.selected_index = 0;
    let menu_zh = core.handle_ui_message(UiToHost::ToggleContextMenu);
    assert!(menu_zh.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items })
            if items.iter().any(|i| i.label == "打开")
                && items.iter().any(|i| i.label == "在文件夹中显示")
                && !items.iter().any(|i| i.label == "Show in Folder")
    )));
}

#[test]
fn wave_a_regressions_zero_hydration_selection_ai_updates_and_layout() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);

    // 1. CloseInlinePreview & ToggleInlinePreview on Placeholder NEVER hydrate.
    let cloud_doc = temp.0.join("OneDrive").join("Specs.docx");
    fs::create_dir_all(cloud_doc.parent().unwrap()).unwrap();
    fs::write(&cloud_doc, b"placeholder").unwrap();
    core.overlay = OverlayState::InlinePreview {
        path: cloud_doc.display().to_string(),
    };
    core.preview_state = PreviewUiState::Placeholder {
        name: "Specs.docx".to_string(),
        path: cloud_doc.display().to_string(),
        provider: "OneDrive".to_string(),
    };
    let toggled_placeholder = core.handle_ui_message(UiToHost::ToggleInlinePreview);
    assert!(
        !toggled_placeholder
            .iter()
            .any(|e| matches!(e, HostEffect::StartPreviewHydration { .. })),
        "ToggleInlinePreview on an open placeholder MUST NOT hydrate"
    );
    assert!(toggled_placeholder.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
            state: PreviewUiState::Hidden
        })
    )));

    // CloseInlinePreview always closes safely without hydrating.
    core.overlay = OverlayState::InlinePreview {
        path: cloud_doc.display().to_string(),
    };
    core.preview_state = PreviewUiState::Placeholder {
        name: "Specs.docx".to_string(),
        path: cloud_doc.display().to_string(),
        provider: "OneDrive".to_string(),
    };
    let closed_inline = core.handle_ui_message(UiToHost::CloseInlinePreview);
    assert!(
        !closed_inline
            .iter()
            .any(|e| matches!(e, HostEffect::StartPreviewHydration { .. }))
    );
    assert!(closed_inline.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
            state: PreviewUiState::Hidden
        })
    )));

    // Opening inline preview via ToggleInlinePreview (Ctrl+Y) uses allow_cloud_download=true (explicit request).
    let note_file = temp.0.join("local.txt");
    fs::write(&note_file, b"hello").unwrap();
    core.results = vec![
        ResultRow {
            id: "f1".to_string(),
            title: "local.txt".to_string(),
            subtitle: temp.0.display().to_string(),
            path: Some(note_file.display().to_string()),
            kind: ResultKind::File,
            availability: Some("local".to_string()),
            category_badge: Some("TXT".to_string()),
            icon_data_uri: None,
            symbol: None,
            snippet: None,
            pdf_page: None,
            has_preview: true,
            highlight_ranges: Vec::new(),
            mtime: None,
            size_bytes: None,
        },
        ResultRow {
            id: "f2".to_string(),
            title: "disk.iso".to_string(),
            subtitle: temp.0.display().to_string(),
            path: Some(
                temp.0
                    .join("OneDrive")
                    .join("disk.iso")
                    .display()
                    .to_string(),
            ),
            kind: ResultKind::File,
            availability: Some("placeholder".to_string()),
            category_badge: Some("ISO".to_string()),
            icon_data_uri: None,
            symbol: None,
            snippet: None,
            pdf_page: None,
            has_preview: false,
            highlight_ranges: Vec::new(),
            mtime: None,
            size_bytes: None,
        },
    ];
    core.selected_index = 0;

    // 2. MoveSelection emits lightweight PushSelectionUpdate (no StateUpdate rebuild).
    let move_eff = core.handle_ui_message(UiToHost::MoveSelection { delta: 1 });
    assert_eq!(core.selected_index, 1);
    assert!(
        move_eff
            .iter()
            .any(|e| matches!(e, HostEffect::PushSelectionUpdate(1)))
    );
    assert!(
        !move_eff
            .iter()
            .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::StateUpdate { .. })))
    );

    // 3. OpenFloatingPreview on unsupported extension (.iso/.exe/.dll/.bin) returns Unavailable without hydration.
    let float_iso = core.handle_ui_message(UiToHost::OpenFloatingPreview);
    assert!(
        !float_iso
            .iter()
            .any(|e| matches!(e, HostEffect::StartPreviewHydration { .. }))
    );
    assert!(float_iso.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
            state: PreviewUiState::Unavailable { .. }
        })
    )));

    // 4. EmptyRecycleBin emits off-borrow HostEffect::EmptyRecycleBin.
    let trash_eff = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "system:empty_trash".to_string(),
        path: "system:empty_trash".to_string(),
    });
    assert!(
        trash_eff
            .iter()
            .any(|e| matches!(e, HostEffect::EmptyRecycleBin))
    );
    assert!(trash_eff.iter().any(|e| matches!(e, HostEffect::HidePanel)));

    // 5. AI CancelAiPrompt emits "cancelled" + ResizePanel, and DismissCard resets card height.
    let cancel_ai = core.handle_ui_message(UiToHost::CancelAiPrompt);
    assert!(cancel_ai.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::AiStreamUpdate(st)) if st.status == "cancelled"
    )));
    assert!(
        cancel_ai
            .iter()
            .any(|e| matches!(e, HostEffect::ResizePanel))
    );

    core.set_script_card_open(true);
    let dismiss = core.handle_ui_message(UiToHost::DismissCard);
    assert!(dismiss.iter().any(|e| matches!(e, HostEffect::ResizePanel)));

    // 6. SetAutoCheckUpdates persists & silent startup update check stays quiet on UpToDate/Error.
    let auto_off = core.handle_ui_message(UiToHost::SetAutoCheckUpdates { enabled: false });
    assert!(!core.settings().auto_check_updates);
    assert!(auto_off.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s)) if !s.auto_check_updates
    )));
    let silent_up_to_date = core.handle_update_check_completed_with_mode(
        UpdateCheckOutcome::UpToDate {
            latest: "0.8.0-rc.1".to_string(),
            current: "0.8.0-rc.1".to_string(),
        },
        true,
    );
    assert!(
        !silent_up_to_date
            .iter()
            .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::Toast { .. })))
    );
    let silent_err = core
        .handle_update_check_completed_with_mode(UpdateCheckOutcome::Error("timeout".into()), true);
    assert!(silent_err.is_empty());

    // 7. Closed SettingsWindow skips SettingsSnapshot pushes; RequestSettingsSnapshot still responds.
    core.set_settings_window_visible(false);
    let hidden_prog = core.handle_gemma_download_finished(Ok(()), false);
    assert!(
        !hidden_prog
            .iter()
            .any(|e| matches!(e, HostEffect::SendToSettings(HostToUi::SettingsSnapshot(_))))
    );

    // 8. Hotkey rollback restores prior hotkey & emits error toast.
    let prev_hk = HotKeyConfig::new(0x0002, 0x20);
    let rollback = core.handle_hotkey_rebind_failed(
        prev_hk,
        HotKeyStatus {
            active: true,
            shortcut: prev_hk.format_shortcut(),
            conflict: None,
        },
        "Conflict".to_string(),
    );
    assert_eq!(core.hotkey_config(), prev_hk);
    assert!(rollback.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
    )));

    // 9. Resize geometry preserves horizontal anchor and clamps inside rcWork, and launch command uses --background.
    let (rx, ry, rw, rh) = compute_resized_window_rect(
        (0, 0, 1280, 720),
        Some(((1280 - 680) / 2, 600, 680)),
        (860, 500),
        96,
    );
    assert_eq!(rw, 860);
    assert_eq!(rh, 500);
    assert_eq!(rx, (1280 - 860) / 2);
    assert!(rx >= 0 && rx + rw <= 1280);
    assert!(ry >= 0 && ry + rh <= 720);
    assert_eq!(
        format_launch_at_login_command(Path::new(r"C:\Program Files\Lumen\lumen-win.exe")),
        r#""C:\Program Files\Lumen\lumen-win.exe" --background"#
    );
}

#[test]
fn wave_b_async_two_lane_search_icons_patched_and_stale_gen_drops() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);

    let sample_file = temp.0.join("quarterly-report.txt");
    fs::write(&sample_file, b"quarterly revenue summary").unwrap();
    core.engine().index_directory(&temp.0, true).unwrap();
    let _ = core.engine().reload();

    let eff = core.handle_ui_message(UiToHost::QueryChanged {
        query: "quarterly".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 0,
    });
    let sched_gen = eff
        .iter()
        .find_map(|e| match e {
            HostEffect::ScheduleAsyncSearch { generation, .. } => Some(*generation),
            _ => None,
        })
        .expect("QueryChanged should schedule async Lane 2 / icon search");
    assert_eq!(sched_gen, core.search_gen_handle().load(Ordering::Acquire));

    let target_row_id = core
        .results
        .iter()
        .find(|r| r.title.contains("quarterly-report.txt"))
        .map(|r| r.id.clone())
        .expect("Lane 1 NameFast should return matching file immediately");

    // Stale icon patch and stale ResultsReady from an older generation MUST be ignored.
    let stale_patch = core.handle_search_worker_event(SearchWorkerEvent::IconsPatched {
        generation: sched_gen.saturating_sub(1),
        icons: vec![(
            target_row_id.clone(),
            "data:image/png;base64,AAAA".to_string(),
        )],
    });
    assert!(stale_patch.is_empty());

    let stale_results = core.handle_search_worker_event(SearchWorkerEvent::ResultsReady {
        generation: sched_gen.saturating_sub(1),
        rows: Vec::new(),
        diagnostic: None,
    });
    assert!(stale_results.is_empty());
    assert!(!core.results.is_empty());

    // Matching generation IconsPatched updates row icon_data_uri in-place and emits HostToUi::IconsPatched.
    let patched = core.handle_search_worker_event(SearchWorkerEvent::IconsPatched {
        generation: sched_gen,
        icons: vec![(
            target_row_id.clone(),
            "data:image/png;base64,BBBB".to_string(),
        )],
    });
    assert!(patched.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::IconsPatched { icons })
            if icons.len() == 1 && icons[0].0 == target_row_id
    )));
    assert_eq!(
        core.results
            .iter()
            .find(|r| r.id == target_row_id)
            .and_then(|r| r.icon_data_uri.as_deref()),
        Some("data:image/png;base64,BBBB")
    );
}

#[test]
fn wave_b_async_preview_dispatch_pdf_page_and_floating_placeholder_guard() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);

    let pdf_like = temp.0.join("handbook.pdf");
    fs::write(&pdf_like, b"%PDF-1.4\n").unwrap();
    core.results = vec![ResultRow {
        id: "pdf1".to_string(),
        title: "handbook.pdf".to_string(),
        subtitle: temp.0.display().to_string(),
        path: Some(pdf_like.display().to_string()),
        kind: ResultKind::File,
        availability: Some("placeholder".to_string()),
        category_badge: Some("PDF".to_string()),
        icon_data_uri: None,
        symbol: None,
        snippet: None,
        pdf_page: None,
        has_preview: true,
        highlight_ranges: Vec::new(),
        mtime: None,
        size_bytes: None,
    }];
    core.selected_index = 0;

    // Explicit OpenFloatingPreview (Space) sets allow_cloud_download = true (macOS parity).
    let float_effs = core.handle_ui_message(UiToHost::OpenFloatingPreview);
    let (float_gen, float_path, allow_dl) = float_effs
        .iter()
        .find_map(|e| match e {
            HostEffect::StartPreviewRender {
                generation,
                path,
                floating: true,
                allow_cloud_download,
                ..
            } => Some((*generation, path.clone(), *allow_cloud_download)),
            _ => None,
        })
        .expect("OpenFloatingPreview must emit async StartPreviewRender");
    assert!(
        allow_dl,
        "Explicit Space/OpenFloatingPreview sets allow_cloud_download = true"
    );
    assert!(float_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
            state: PreviewUiState::Loading { .. }
        })
    )));

    // When worker returns Placeholder with allow_cloud_download=false, HostCore MUST show confirmation, not hydrate.
    let placeholder_effs = core.handle_preview_render_completed(PreviewRenderResultMsg {
        generation: float_gen,
        path: float_path.clone(),
        floating: true,
        allow_cloud_download: false,
        outcome: PreviewOutcome::Placeholder {
            name: "handbook.pdf".to_string(),
            path: float_path,
            provider: "OneDrive".to_string(),
        },
    });
    assert!(
        !placeholder_effs
            .iter()
            .any(|e| matches!(e, HostEffect::StartPreviewHydration { .. }))
    );
    assert!(placeholder_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
            state: PreviewUiState::Placeholder { .. }
        })
    )));

    // PreviewPdfPage dispatches StartPreviewRender with the requested page and drops stale completions.
    let page_effs = core.handle_ui_message(UiToHost::PreviewPdfPage { page: 4 });
    let page_gen = page_effs
        .iter()
        .find_map(|e| match e {
            HostEffect::StartPreviewRender {
                generation,
                page: 4,
                ..
            } => Some(*generation),
            _ => None,
        })
        .expect("PreviewPdfPage must dispatch StartPreviewRender with page=4");
    assert!(
        core.handle_preview_render_completed(PreviewRenderResultMsg {
            generation: page_gen.saturating_sub(1),
            path: pdf_like.display().to_string(),
            floating: false,
            allow_cloud_download: false,
            outcome: PreviewOutcome::Unavailable {
                path: pdf_like.display().to_string(),
                reason: "stale".to_string(),
            },
        })
        .is_empty()
    );
}

#[test]
fn wave_b_deferred_startup_frecency_selection_passthrough_and_zh_l10n() {
    let temp = create_smoke_temp_dir().unwrap();
    let db_path = temp.0.join("lumen.db");
    let settings_path = temp.0.join("settings.json");
    let settings = WinSettings {
        locale: Some("zh-CN".to_string()),
        scripts_enabled: true,
        ..WinSettings::default()
    };
    let engine = EngineHandle::open(&db_path).unwrap();

    let mut core = HostCore::new_deferred_discovery(
        engine,
        settings,
        settings_path,
        Box::new(NoopDialogAdapter),
        false,
        "zh-CN".to_string(),
    );
    assert!(core.apps_handle().entries().is_empty());

    // Async startup discovery refreshes apps & scripts cleanly.
    let catalog = AppCatalog::new(vec![crate::apps::AppEntry {
        id: "wechat".to_string(),
        name: "微信".to_string(),
        launch_path: PathBuf::from(r"C:\Apps\WeChat.exe"),
        ..Default::default()
    }]);
    core.refresh_apps(catalog);
    assert_eq!(core.apps_handle().entries().len(), 1);

    let script_dir = temp.0.join("scripts");
    fs::create_dir_all(&script_dir).unwrap();
    let script_file = script_dir.join("selected.bat");
    fs::write(&script_file, "@echo off\r\necho %LUMEN_SELECTED_PATHS%\r\n").unwrap();
    core.update_scripts_catalog(ScriptCatalog::scan(Some(&script_dir)));

    // Captured SelectedFiles forwards into HostEffect::RunScript.selected_paths.
    let file_a = temp.0.join("a.txt").display().to_string();
    let file_b = temp.0.join("b.txt").display().to_string();
    let _ = core.prepare_for_show_with_context(
        0,
        Some(CapturedContext::SelectedFiles {
            paths: vec![file_a.clone(), file_b.clone()],
            app_name: Some("Explorer".to_string()),
        }),
    );
    let script_id = core.scripts.views()[0].id.clone();
    let script_effs = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: script_id.clone(),
        path: script_id,
    });
    assert!(script_effs.iter().any(|e| matches!(
        e,
        HostEffect::RunScript { selected_paths, .. }
            if selected_paths == &vec![file_a.clone(), file_b.clone()]
    )));

    // zh-CN localized toasts (e.g. missing snippet delete or AI provider remove).
    let del_snip = core.handle_ui_message(UiToHost::DeleteSnippet {
        id: "missing-id".to_string(),
    });
    assert!(del_snip.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast { message, is_error: true })
            if message == "未找到该短语"
    )));
}

struct MockOfflineGemmaDialog {
    selected: Option<PathBuf>,
}

impl OfflineGemmaDialogAdapter for MockOfflineGemmaDialog {
    fn pick_offline_gemma_file(&self) -> Option<PathBuf> {
        self.selected.clone()
    }
}

#[test]
fn wave_c_embedding_config_test_and_offline_import_transitions() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);
    let isolated_gemma = temp.0.join("Gemma2");
    core.gemma_home_override = Some(isolated_gemma.clone());

    // 1. SetEmbeddingConfig updates settings, persists, and emits localized toast + snapshot.
    let cfg_effs = core.handle_ui_message(UiToHost::SetEmbeddingConfig {
        backend: "local_openai".to_string(),
        local_openai_url: "http://127.0.0.1:11434/v1/".to_string(),
        local_openai_model: "nomic-embed-text".to_string(),
        gemma_mirror: "hf_mirror".to_string(),
    });
    assert!(cfg_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
            if s.embedding_backend == "local_openai"
                && s.local_openai_url == "http://127.0.0.1:11434/v1"
                && s.local_openai_model == "nomic-embed-text"
                && s.gemma_mirror == "hf_mirror"
    )));
    assert!(cfg_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast { message, is_error: false })
            if message == "已更新语义模型设置"
    )));

    // DownloadGemmaAssets propagates configured mirror (`hf_mirror`) into StartGemmaDownload.
    let dl_effs = core.handle_ui_message(UiToHost::DownloadGemmaAssets {
        include_projector: false,
    });
    assert!(dl_effs.iter().any(|e| matches!(
        e,
        HostEffect::StartGemmaDownload {
            include_projector: false,
            mirror,
            ..
        } if mirror == "hf_mirror"
    )));
    let _ = core.handle_gemma_download_finished(Err("cancelled".into()), true);

    // 2. TestLocalOpenAiEmbedding transitions pending -> success / failure + snapshot + toast.
    let test_req = core.handle_ui_message(UiToHost::TestLocalOpenAiEmbedding {
        url: "http://127.0.0.1:11434/v1".to_string(),
        model: "nomic-embed-text".to_string(),
    });
    assert!(test_req.iter().any(|e| matches!(
        e,
        HostEffect::TestLocalOpenAiEmbedding { url, model }
            if url == "http://127.0.0.1:11434/v1" && model == "nomic-embed-text"
    )));
    assert!(test_req.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
            if s.local_openai_test_result.is_some()
    )));

    let test_ok = core.handle_local_openai_embedding_tested(Ok(768));
    assert!(test_ok.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
            if s.local_openai_test_result
                .as_deref()
                .is_some_and(|m| m.contains("768"))
    )));
    assert!(test_ok.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast { message, is_error: false })
            if message.contains("768")
    )));

    let test_err = core.handle_local_openai_embedding_tested(Err("connection refused".into()));
    assert!(test_err.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast { message, is_error: true })
            if message.contains("connection refused")
    )));

    // 3. Mockable OfflineGemmaDialogAdapter + ImportOfflineGemmaFile transitions.
    let specs = parse_win32_filter_specs(OFFLINE_GEMMA_FILE_FILTER);
    assert_eq!(
        specs,
        vec![
            (
                "Gemma Assets (*.gguf;*.zip)".to_string(),
                "*.gguf;*.zip".to_string()
            ),
            ("All Files (*.*)".to_string(), "*.*".to_string()),
        ]
    );

    let pick_effs = core.handle_ui_message(UiToHost::ImportOfflineGemmaFile);
    assert!(
        pick_effs
            .iter()
            .any(|e| matches!(e, HostEffect::PickOfflineGemmaFile))
    );

    let cancelled_pick =
        core.pick_and_import_offline_gemma_with(&MockOfflineGemmaDialog { selected: None });
    assert!(cancelled_pick.is_empty());

    let chosen_src = temp.0.join("embeddinggemma-300M-Q4_K_M.gguf");
    let import_start = core.pick_and_import_offline_gemma_with(&MockOfflineGemmaDialog {
        selected: Some(chosen_src.clone()),
    });
    assert!(import_start.iter().any(|e| matches!(
        e,
        HostEffect::ImportOfflineGemmaFile { src_path, gemma_home }
            if src_path == &chosen_src && gemma_home == &isolated_gemma
    )));

    let import_ok = core.handle_offline_gemma_imported(Ok(OfflineGemmaImportKind::Model));
    assert!(import_ok.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
            if s.gemma_status.status_message.is_some()
    )));
    assert!(import_ok.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast {
            is_error: false,
            ..
        })
    )));

    let import_err = core.handle_offline_gemma_imported(Err("SHA-256 mismatch".into()));
    assert!(import_err.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast { message, is_error: true })
            if message.contains("SHA-256 mismatch")
    )));
}

#[test]
fn rc3_regressions_preview_toggle_deferred_shell_clear_query_discovery_quick_copy_and_update_channel()
 {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);

    let doc_a = temp.0.join("alpha.txt");
    let doc_b = temp.0.join("beta.txt");
    fs::write(&doc_a, b"alpha").unwrap();
    fs::write(&doc_b, b"beta").unwrap();

    let make_file_row = |id: &str, name: &str, path: &Path| ResultRow {
        id: id.to_string(),
        title: name.to_string(),
        subtitle: temp.0.display().to_string(),
        path: Some(path.display().to_string()),
        kind: ResultKind::File,
        availability: Some("local".to_string()),
        category_badge: Some("TXT".to_string()),
        icon_data_uri: None,
        symbol: None,
        snippet: None,
        pdf_page: None,
        has_preview: true,
        highlight_ranges: Vec::new(),
        mtime: None,
        size_bytes: None,
    };

    // 1. Ctrl+Y & Space set allow_cloud_download = true; passive MoveSelection stays false; second Space hides.
    core.results = vec![
        make_file_row("f1", "alpha.txt", &doc_a),
        make_file_row("f2", "beta.txt", &doc_b),
    ];
    core.selected_index = 0;

    let inline_effs = core.handle_ui_message(UiToHost::ToggleInlinePreview);
    assert!(inline_effs.iter().any(|e| matches!(
        e,
        HostEffect::StartPreviewRender {
            floating: false,
            allow_cloud_download: true,
            ..
        }
    )));

    let move_inline_effs = core.handle_ui_message(UiToHost::MoveSelection { delta: 1 });
    assert!(move_inline_effs.iter().any(|e| matches!(
        e,
        HostEffect::StartPreviewRender {
            floating: false,
            allow_cloud_download: false,
            ..
        }
    )));
    let _ = core.handle_ui_message(UiToHost::CloseInlinePreview);

    let float_open_effs = core.handle_ui_message(UiToHost::OpenFloatingPreview);
    assert!(float_open_effs.iter().any(|e| matches!(
        e,
        HostEffect::StartPreviewRender {
            floating: true,
            allow_cloud_download: true,
            ..
        }
    )));
    core.set_floating_preview_open(true);
    let move_float_effs = core.handle_ui_message(UiToHost::MoveSelection { delta: -1 });
    assert!(move_float_effs.iter().any(|e| matches!(
        e,
        HostEffect::StartPreviewRender {
            floating: true,
            allow_cloud_download: false,
            ..
        }
    )));
    let float_toggle_off = core.handle_ui_message(UiToHost::OpenFloatingPreview);
    assert!(!core.floating_preview_open());
    assert!(
        float_toggle_off
            .iter()
            .any(|e| matches!(e, HostEffect::HideFloatingPreview))
    );

    // 2. RunQuickAction copy_name / copy_path emits localized CopyText & keeps panel open.
    core.selected_index = 0;
    let copy_name_effs = core.handle_ui_message(UiToHost::RunQuickAction {
        action_id: "copy_name".to_string(),
    });
    assert!(
        !copy_name_effs
            .iter()
            .any(|e| matches!(e, HostEffect::HidePanel))
    );
    assert!(copy_name_effs.iter().any(|e| matches!(
        e,
        HostEffect::CopyText {
            text,
            toast_message: Some(toast),
        } if text == "alpha.txt" && toast == "已复制：alpha.txt"
    )));

    let copy_path_effs = core.handle_ui_message(UiToHost::RunQuickAction {
        action_id: "copy_path".to_string(),
    });
    assert!(
        !copy_path_effs
            .iter()
            .any(|e| matches!(e, HostEffect::HidePanel))
    );
    assert!(copy_path_effs.iter().any(|e| matches!(
        e,
        HostEffect::CopyText {
            text,
            toast_message: Some(toast),
        } if text == &doc_a.display().to_string() && toast.starts_with("已复制：")
    )));

    // 3. Ctrl+Enter (`alternate: true`) emits PerformShellAction("reveal") + HidePanel and clears query.
    core.query = "alpha".to_string();
    core.scope_stack = vec![ScopeBreadcrumb {
        path: temp.0.display().to_string(),
        name: "temp".to_string(),
    }];
    core.captured_context = Some(Arc::new(CapturedContext::ClipboardText {
        text: "clip".to_string(),
    }));
    let prev_gen = core.search_gen_handle().load(Ordering::Acquire);
    let reveal_effs = core.handle_ui_message(UiToHost::Activate {
        index: 0,
        alternate: true,
        expected_id: None,
        results_gen: None,
    });
    assert!(reveal_effs.iter().any(|e| matches!(
        e,
        HostEffect::PerformShellAction { action_id, path }
            if action_id == "reveal" && path == &doc_a.display().to_string()
    )));
    assert!(
        reveal_effs
            .iter()
            .any(|e| matches!(e, HostEffect::HidePanel))
    );
    assert!(core.query.is_empty());
    assert!(core.scope_stack.is_empty());
    assert!(core.results.is_empty());
    assert!(core.captured_context.is_none());
    assert!(core.search_gen_handle().load(Ordering::Acquire) > prev_gen);

    // 4. ClosePanel / dismiss_transient_state also clears query & scope cleanly.
    core.query = "stale".to_string();
    core.scope_stack = vec![ScopeBreadcrumb {
        path: temp.0.display().to_string(),
        name: "temp".to_string(),
    }];
    let close_effs = core.handle_ui_message(UiToHost::ClosePanel);
    assert!(close_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::StateUpdate { query, scope_stack, .. })
            if query.is_empty() && scope_stack.is_empty()
    )));
    assert!(core.query.is_empty());
    assert!(core.scope_stack.is_empty());

    // 5. `?` discovery & FillQuery sets query, refreshes results, and emits StateUpdate + ResizePanel.
    let q_effs = core.handle_ui_message(UiToHost::QueryChanged {
        query: "？".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 0,
    });
    assert!(
        !q_effs
            .iter()
            .any(|e| matches!(e, HostEffect::ScheduleAsyncSearch { .. })),
        "bare `？` must not schedule async Lane 2 file search"
    );
    let tr_idx = core
        .results
        .iter()
        .position(|r| r.kind == ResultKind::CommandHint && r.path.as_deref() == Some("tr "))
        .expect("expected `tr ` CommandHint row");
    let fill_effs = core.handle_ui_message(UiToHost::Activate {
        index: tr_idx,
        alternate: false,
        expected_id: None,
        results_gen: None,
    });
    assert_eq!(core.query, "tr ");
    assert_eq!(core.selected_index, 0);
    assert!(
        core.results
            .iter()
            .any(|r| r.kind == ResultKind::Translation)
    );
    assert!(fill_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::StateUpdate { query, .. }) if query == "tr "
    )));
    assert!(
        fill_effs
            .iter()
            .any(|e| matches!(e, HostEffect::ResizePanel))
    );

    // 6. SetUpdateChannel persists, resets update_status, and emits SettingsSnapshot + toast.
    core.update_status = UpdateStatusView {
        state: "available".to_string(),
        latest_version: Some("0.9.0".to_string()),
        ..UpdateStatusView::default()
    };
    let ch_effs = core.handle_ui_message(UiToHost::SetUpdateChannel {
        channel: UpdateChannel::Prerelease,
    });
    assert_eq!(core.settings().update_channel, UpdateChannel::Prerelease);
    assert_eq!(core.update_status, UpdateStatusView::default());
    assert!(ch_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
            if s.update_channel == UpdateChannel::Prerelease
                && s.update_status == UpdateStatusView::default()
    )));
    assert!(ch_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast {
            is_error: false,
            ..
        })
    )));
    let reloaded = WinSettings::load(&core.settings_path).unwrap();
    assert_eq!(reloaded.update_channel, UpdateChannel::Prerelease);
}

#[test]
fn wave_rc4_shell_handlers_scripts_clipboard_and_gemma_snapshot_order() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);

    // 1. handle_gemma_download_finished must set gemma_status_msg BEFORE pushing SettingsSnapshot.
    core.gemma_downloading = true;
    let dl_effs = core.handle_gemma_download_finished(Ok(()), false);
    let pushed_msg = dl_effs
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s)) => {
                s.gemma_status.status_message.clone()
            }
            _ => None,
        })
        .expect("SettingsSnapshot pushed with gemma_status.status_message");
    assert!(
        pushed_msg.contains("automatically") || pushed_msg.contains("自动启用"),
        "unexpected status_message: {pushed_msg}"
    );
    assert!(
        core.settings.gemma_semantic_enabled,
        "successful Gemma download should auto-enable semantic search"
    );
    assert!(
        dl_effs
            .iter()
            .any(|e| matches!(e, HostEffect::TriggerGemmaIndex)),
        "successful Gemma download should automatically kick off indexing"
    );

    let dl_err_effs =
        core.handle_gemma_download_finished(Err("network timeout".to_string()), false);
    let pushed_err_msg = dl_err_effs
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s)) => {
                s.gemma_status.status_message.clone()
            }
            _ => None,
        })
        .expect("SettingsSnapshot pushed with error status_message");
    assert!(pushed_err_msg.contains("network timeout"));

    // 2. SetExplorerQuicklookEnabled persists & updates SettingsSnapshot.
    let ql_effs = core.handle_ui_message(UiToHost::SetExplorerQuicklookEnabled { enabled: false });
    assert!(!core.settings().explorer_quicklook_enabled);
    assert!(ql_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
            if !s.explorer_quicklook_enabled
    )));
    let reloaded = WinSettings::load(&core.settings_path).unwrap();
    assert!(!reloaded.explorer_quicklook_enabled);

    // 3. SetIndexingPaused & RestartWatcher update IndexStatusView.
    let pause_effs = core.handle_ui_message(UiToHost::SetIndexingPaused { paused: true });
    assert!(pause_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::StateUpdate { index_status, .. })
            if index_status.indexing_paused && index_status.watcher_state == "paused"
    )));
    let restart_effs = core.handle_ui_message(UiToHost::RestartWatcher);
    assert!(restart_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::StateUpdate { index_status, .. })
            if !index_status.indexing_paused
    )));

    // 4. RequestContentScopePreview emits HostEffect::RequestContentScopePreview & updates snapshot on completion.
    let preview_effs = core.handle_ui_message(UiToHost::RequestContentScopePreview {
        scope: IndexScopeView::default(),
    });
    assert!(
        preview_effs
            .iter()
            .any(|e| matches!(e, HostEffect::RequestContentScopePreview(_)))
    );
    let ready_effs = core.handle_content_scope_preview_ready(Ok(ContentScopePreviewView {
        total_files: 42,
        pdf: 12,
        ..ContentScopePreviewView::default()
    }));
    assert!(ready_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
            if s.content_scope_preview.as_ref().is_some_and(|p| p.total_files == 42 && p.pdf == 12)
    )));

    // 5. OpenSnippetsWithPrefill populates pending_snippet_prefill and SaveSnippet clears it.
    let snip_effs = core.handle_ui_message(UiToHost::OpenSnippetsWithPrefill {
        content: "hello snippet".to_string(),
    });
    assert!(snip_effs.iter().any(|e| matches!(
        e,
        HostEffect::OpenSettingsWindow(Some(tab)) if tab == "snippets"
    )));
    assert!(snip_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
            if s.pending_snippet_prefill.as_deref() == Some("hello snippet")
    )));
    let _ = core.handle_ui_message(UiToHost::SaveSnippet {
        id: None,
        title: "Greeting".to_string(),
        alias: "!greet".to_string(),
        content: "hello snippet".to_string(),
        pinned_to_home: false,
    });
    assert_eq!(core.settings_snapshot().pending_snippet_prefill, None);

    // 6. Clipboard ResultsUpdate includes clipboard_items only in clipboard mode (requires opt-in).
    let _ = core.handle_ui_message(UiToHost::SetClipboardConfig {
        enabled: true,
        limit: 50,
    });
    core.record_system_clipboard_change(201, false, Some("clipboard-needle".to_string()), None);
    let normal_effs = core.handle_ui_message(UiToHost::QueryChanged {
        query: "hello".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 0,
    });
    assert!(normal_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::ResultsUpdate { panel_mode, clipboard_items, .. })
            if panel_mode == "search" && clipboard_items.is_empty()
    )));
    let cb_effs = core.handle_ui_message(UiToHost::QueryChanged {
        query: String::new(),
        scope_stack: Vec::new(),
        mode: Some("clipboard".to_string()),
        query_gen: 0,
    });
    assert!(cb_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::ResultsUpdate { panel_mode, clipboard_items, .. })
                if panel_mode == "clipboard" && clipboard_items.iter().any(|c| c.preview.contains("clipboard-needle"))
        )));

    // 6b. Clipboard image + single local image file auto-preview URL, split geometry, and Ctrl+Y/Space.
    let clip_img_path = temp.0.join("sample-clip.png");
    let clip_png = crate::clipboard::encode_png_rgba(4, 4, &[255u8; 64]).unwrap();
    fs::write(&clip_img_path, &clip_png).unwrap();
    core.record_system_clipboard_image(202, false, clip_png.clone(), None, None);
    core.record_system_clipboard_files(
        203,
        false,
        vec![clip_img_path.to_string_lossy().into_owned()],
        Some("Explorer".to_string()),
    );
    let cb_media_effs = core.handle_ui_message(UiToHost::QueryChanged {
        query: "cb".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 0,
    });
    assert!(cb_media_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::ResultsUpdate { panel_mode, clipboard_items, .. })
                if panel_mode == "clipboard"
                    && clipboard_items.iter().any(|c| c.kind == "files" && c.image_data_uri.as_deref().is_some_and(|u| u.starts_with(PREVIEW_ORIGIN)))
                    && clipboard_items.iter().any(|c| c.kind == "image" && c.image_data_uri.as_deref().is_some_and(|u| u.starts_with(PREVIEW_ORIGIN)))
        )), "expected both image and single-image file clipboard items to get PREVIEW_ORIGIN preview URLs");

    let (cb_w, cb_h) = core.current_logical_size();
    assert!(
        cb_w >= 760,
        "clipboard split panel width should be >= 760, got {cb_w}"
    );
    assert!(cb_h >= PanelGeometry::HEADER_HEIGHT + PanelGeometry::FOOTER_HEIGHT + 340);

    // Selected item 0 is the copied PNG file -> Ctrl+Y opens inline preview.
    let cb_ctrl_y = core.handle_ui_message(UiToHost::ToggleInlinePreview);
    assert!(matches!(core.overlay, OverlayState::InlinePreview { .. }));
    assert!(cb_ctrl_y.iter().any(|e| matches!(
        e,
        HostEffect::StartPreviewRender { path, floating: false, .. }
            if path == &clip_img_path.to_string_lossy()
    )));
    let _ = core.handle_ui_message(UiToHost::ToggleInlinePreview);
    assert!(matches!(core.overlay, OverlayState::None));

    // Move selection to clipboard image item and press Space (OpenFloatingPreview).
    let _ = core.handle_ui_message(UiToHost::MoveSelection { delta: 1 });
    let cb_space = core.handle_ui_message(UiToHost::OpenFloatingPreview);
    assert!(
        cb_space
            .iter()
            .any(|e| matches!(e, HostEffect::StartPreviewRender { floating: true, .. }))
    );
    let _ = core.handle_ui_message(UiToHost::CloseFloatingPreview);

    // 7. ScriptEntry.argument prompts via ScriptArgumentPrompt when no inline arg was typed;
    //    SubmitScriptArgument dispatches RunScript; Silent & Compact modes do not force script_card_open.
    let script_dir = temp.0.join("rc4-scripts");
    fs::create_dir_all(&script_dir).unwrap();
    fs::write(
            script_dir.join("deploy.bat"),
            "@echo off\r\nrem @lumen.title Deploy\r\nrem @lumen.alias dep\r\nrem @lumen.mode silent\r\nrem @lumen.argument1 target env\r\necho deployed\r\n",
        )
        .unwrap();
    fs::write(
        script_dir.join("compact.bat"),
        "@echo off\r\nrem @lumen.title Compact\r\nrem @lumen.mode compact\r\necho ok-compact\r\n",
    )
    .unwrap();
    core.update_scripts_catalog(ScriptCatalog::scan(Some(&script_dir)));
    let deploy_id = core
        .scripts
        .entries()
        .iter()
        .find(|s| s.alias == "dep")
        .unwrap()
        .id
        .clone();
    let compact_id = core
        .scripts
        .entries()
        .iter()
        .find(|s| s.title == "Compact")
        .unwrap()
        .id
        .clone();

    core.query = "dep".to_string();
    let prompt_effs = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: deploy_id.clone(),
        path: deploy_id.clone(),
    });
    assert!(prompt_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::ScriptArgumentPrompt { script_id, placeholder, .. })
            if script_id == &deploy_id && placeholder == "target env"
    )));
    assert!(
        !prompt_effs
            .iter()
            .any(|e| matches!(e, HostEffect::RunScript { .. }))
    );

    let submit_effs = core.handle_ui_message(UiToHost::SubmitScriptArgument {
        script_id: deploy_id.clone(),
        argument: "staging".to_string(),
    });
    assert!(submit_effs.iter().any(|e| matches!(
        e,
        HostEffect::RunScript { entry, argument, .. }
            if entry.id == deploy_id && argument.as_deref() == Some("staging")
    )));
    assert!(!core.script_card_open);

    let silent_out_effs = core.handle_script_output(
        ScriptMode::Silent,
        ScriptOutputView {
            script_id: deploy_id,
            title: "Deploy".to_string(),
            exit_code: 0,
            stdout: "deployed to staging".to_string(),
            stderr: String::new(),
            truncated: false,
        },
    );
    assert!(!core.script_card_open);
    assert!(silent_out_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast {
            is_error: false,
            ..
        })
    )));
    assert!(
        !silent_out_effs
            .iter()
            .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::ScriptOutput(_))))
    );

    let compact_ok_effs = core.handle_script_output(
        ScriptMode::Compact,
        ScriptOutputView {
            script_id: compact_id.clone(),
            title: "Compact".to_string(),
            exit_code: 0,
            stdout: "ok-compact".to_string(),
            stderr: String::new(),
            truncated: false,
        },
    );
    assert!(!core.script_card_open);
    assert!(compact_ok_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast { message, is_error: false })
            if message == "ok-compact"
    )));

    let compact_err_effs = core.handle_script_output(
        ScriptMode::Compact,
        ScriptOutputView {
            script_id: compact_id,
            title: "Compact".to_string(),
            exit_code: 1,
            stdout: String::new(),
            stderr: "boom".to_string(),
            truncated: false,
        },
    );
    assert!(core.script_card_open);
    assert!(
        compact_err_effs
            .iter()
            .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::ScriptOutput(_))))
    );

    // 8. OpenContextMenuAt selects index and opens context menu; FloatingPreviewReady emits FloatingPreviewUpdate.
    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: "hello".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 0,
    });
    if !core.results.is_empty() {
        let ctx_effs = core.handle_ui_message(UiToHost::OpenContextMenuAt {
            index: 0,
            expected_id: None,
            results_gen: None,
        });
        assert!(ctx_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, .. })
        )));
    }
    let fp_effs = core.handle_ui_message(UiToHost::FloatingPreviewReady);
    assert!(fp_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::FloatingPreviewUpdate { .. })
    )));

    // 9. Update check records last_update_check_at in SettingsSnapshot.
    let _ = core.handle_update_check_completed_with_mode(
        UpdateCheckOutcome::UpToDate {
            current: "0.8.0".to_string(),
            latest: "0.8.0".to_string(),
        },
        false,
    );
    assert!(core.settings_snapshot().last_update_check_at.is_some());
}

#[test]
fn wave2a_quicklook_wiring_tray_state_and_context_actions() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);

    // 1. Unified preview formats: inline & floating QuickLook accept .pptx/.zip/.mp4/.url/folders
    //    and reject .iso/.exe/.dll/.bin without hydration.
    let sample_dir = temp.0.join("DocsFolder");
    fs::create_dir_all(&sample_dir).unwrap();
    for name in [
        "deck.pptx",
        "bundle.zip",
        "clip.mp4",
        "link.url",
        "song.mp3",
    ] {
        let p = sample_dir.join(name);
        fs::write(&p, b"placeholder").unwrap();
        core.results = vec![ResultRow {
            id: format!("id-{name}"),
            title: name.to_string(),
            subtitle: sample_dir.display().to_string(),
            path: Some(p.display().to_string()),
            kind: ResultKind::File,
            availability: Some("local".to_string()),
            category_badge: None,
            icon_data_uri: None,
            symbol: None,
            snippet: None,
            pdf_page: None,
            has_preview: true,
            highlight_ranges: Vec::new(),
            mtime: None,
            size_bytes: None,
        }];
        core.selected_index = 0;
        let inline_effs = core.handle_ui_message(UiToHost::ToggleInlinePreview);
        assert!(
            inline_effs.iter().any(|e| matches!(
                e,
                HostEffect::StartPreviewRender {
                    floating: false,
                    ..
                }
            )),
            "{name} should trigger inline StartPreviewRender"
        );
        let _ = core.handle_ui_message(UiToHost::CloseInlinePreview);

        let float_effs = core.handle_ui_message(UiToHost::OpenFloatingPreview);
        assert!(
            float_effs
                .iter()
                .any(|e| matches!(e, HostEffect::StartPreviewRender { floating: true, .. })),
            "{name} should trigger floating StartPreviewRender"
        );
        let _ = core.handle_ui_message(UiToHost::CloseInlinePreview);
        let _ = core.handle_ui_message(UiToHost::CloseFloatingPreview);
    }
    core.results = vec![ResultRow {
        id: "dir-row".to_string(),
        title: "DocsFolder".to_string(),
        subtitle: temp.0.display().to_string(),
        path: Some(sample_dir.display().to_string()),
        kind: ResultKind::File,
        availability: Some("local".to_string()),
        category_badge: Some("Folder".to_string()),
        icon_data_uri: None,
        symbol: Some("folder".to_string()),
        snippet: None,
        pdf_page: None,
        has_preview: true,
        highlight_ranges: Vec::new(),
        mtime: None,
        size_bytes: None,
    }];
    core.selected_index = 0;
    assert!(
        core.handle_ui_message(UiToHost::ToggleInlinePreview)
            .iter()
            .any(|e| matches!(
                e,
                HostEffect::StartPreviewRender {
                    floating: false,
                    ..
                }
            ))
    );
    let _ = core.handle_ui_message(UiToHost::CloseInlinePreview);

    // 2. SetExplorerQuicklookEnabled emits SyncQuickLookHook(enabled).
    let hook_off = core.handle_ui_message(UiToHost::SetExplorerQuicklookEnabled { enabled: false });
    assert!(
        hook_off
            .iter()
            .any(|e| matches!(e, HostEffect::SyncQuickLookHook(false)))
    );
    let hook_on = core.handle_ui_message(UiToHost::SetExplorerQuicklookEnabled { enabled: true });
    assert!(
        hook_on
            .iter()
            .any(|e| matches!(e, HostEffect::SyncQuickLookHook(true)))
    );

    // 3. Explorer QuickLook opens floating window immediately on Loading/Unavailable/Downloading/Ready
    //    with from_explorer=true, without setting InlinePreview overlay.
    let iso_path = sample_dir.join("disk.iso");
    let ql_iso = core.open_explorer_quicklook_preview(iso_path.display().to_string());
    assert!(core.floating_preview_open());
    assert!(core.floating_preview_from_explorer());
    assert!(matches!(core.overlay, OverlayState::None));
    assert!(ql_iso.iter().any(|e| matches!(
        e,
        HostEffect::ShowFloatingPreview(PreviewUiState::Unavailable { .. })
    )));
    assert!(ql_iso.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::FloatingPreviewUpdate {
            state: PreviewUiState::Unavailable { .. },
            from_explorer: true,
            ..
        })
    )));

    let doc_path = sample_dir.join("report.pdf");
    fs::write(&doc_path, b"%PDF-1.7\n").unwrap();
    let ql_pdf = core.open_explorer_quicklook_preview(doc_path.display().to_string());
    let render_gen = ql_pdf
        .iter()
        .find_map(|e| match e {
            HostEffect::StartPreviewRender {
                generation,
                floating: true,
                allow_cloud_download: true,
                ..
            } => Some(*generation),
            _ => None,
        })
        .expect("expected Explorer QuickLook StartPreviewRender");
    assert!(ql_pdf.iter().any(|e| matches!(
        e,
        HostEffect::ShowFloatingPreview(PreviewUiState::Loading { .. })
    )));
    let ready_effs = core.handle_preview_render_completed(PreviewRenderResultMsg {
        generation: render_gen,
        path: doc_path.display().to_string(),
        floating: true,
        allow_cloud_download: true,
        outcome: PreviewOutcome::Ready(crate::protocol::PreviewPayload {
            title: "report.pdf".to_string(),
            path: doc_path.display().to_string(),
            format: "pdf".to_string(),
            token: "tok".to_string(),
            url: format!("{PREVIEW_ORIGIN}/doc/tok"),
            csp_nonce: "nonce".to_string(),
            viewport_height: 520,
            match_count: 0,
            sheet_names: Vec::new(),
            active_sheet: 0,
            current_page: 1,
            total_pages: 3,
        }),
    });
    assert!(ready_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::FloatingPreviewUpdate {
            state: PreviewUiState::Ready(_),
            from_explorer: true,
            ..
        })
    )));
    let page_effs = core.handle_ui_message(UiToHost::PreviewPdfPage { page: 2 });
    assert!(page_effs.iter().any(|e| matches!(
        e,
        HostEffect::StartPreviewRender {
            path,
            page: 2,
            floating: true,
            ..
        } if path == &doc_path.display().to_string()
    )));
    let close_effs = core.handle_ui_message(UiToHost::CloseFloatingPreview);
    assert!(
        close_effs
            .iter()
            .any(|e| matches!(e, HostEffect::HideFloatingPreview))
    );
    assert!(!core.floating_preview_open());
    assert!(!core.floating_preview_from_explorer());

    // 4. TrayMenuState reflects locale, IndexStatusView, and available update version.
    let idx_ready = crate::protocol::IndexStatusView {
        ready: true,
        total_items: 256,
        documents: 42,
        ..Default::default()
    };
    let upd_avail = UpdateStatusView {
        state: "available".to_string(),
        latest_version: Some("0.8.1".to_string()),
        ..Default::default()
    };
    let tray_zh = build_tray_menu_state(true, &idx_ready, &upd_avail);
    assert!(tray_zh.zh);
    assert!(tray_zh.status_line.contains("256"));
    assert_eq!(tray_zh.detail_line.as_deref(), Some("已索引正文 42 篇"));
    assert_eq!(tray_zh.update_available_version.as_deref(), Some("0.8.1"));

    let tray_en = build_tray_menu_state(
        false,
        &crate::protocol::IndexStatusView {
            indexing_paused: true,
            total_items: 10,
            watcher_state: "failed".to_string(),
            ..Default::default()
        },
        &UpdateStatusView::default(),
    );
    assert!(tray_en.status_line.contains("Indexing Paused"));
    assert_eq!(tray_en.detail_line.as_deref(), Some("File watcher error"));
    assert_eq!(tray_en.update_available_version, None);

    // 5. New context actions: search_in_parent, pin_folder, clipboard actions, snippet actions.
    let child_file = sample_dir.join("notes.txt");
    fs::write(&child_file, b"hello").unwrap();
    let parent_eff = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "search_in_parent".to_string(),
        path: child_file.display().to_string(),
    });
    assert_eq!(
        core.scope_stack.last().map(|s| s.path.as_str()),
        Some(sample_dir.to_string_lossy().as_ref())
    );
    assert!(
        parent_eff
            .iter()
            .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::StateUpdate { .. })))
    );

    let pin_eff = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "pin_folder".to_string(),
        path: sample_dir.display().to_string(),
    });
    assert!(
        core.settings
            .quick_switch_folders
            .iter()
            .any(|f| f.pinned && f.path == sample_dir.display().to_string())
    );
    assert!(pin_eff.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast {
            is_error: false,
            ..
        })
    )));
    let _unpin_eff = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "pin_folder".to_string(),
        path: sample_dir.display().to_string(),
    });
    assert!(
        !core
            .settings
            .quick_switch_folders
            .iter()
            .any(|f| f.path == sample_dir.display().to_string())
    );

    // Clipboard context actions: copy_clipboard, clipboard_toggle_pin, clipboard_save_snippet, clipboard_delete, clipboard_clear.
    let _ = core.handle_ui_message(UiToHost::SetClipboardConfig {
        enabled: true,
        limit: 50,
    });
    core.record_system_clipboard_change(
        301,
        false,
        Some("first line\nsecond line".to_string()),
        None,
    );
    core.record_system_clipboard_change(302, false, Some("another clip".to_string()), None);
    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: "cb ".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 0,
    });
    assert!(core.results.len() >= 2);
    core.selected_index = 0;
    let first_id = core.results[0].id.clone();
    let first_path_text = core.results[0].path.clone().unwrap_or_default();

    let copy_cb = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "copy_clipboard".to_string(),
        path: first_path_text.clone(),
    });
    assert!(copy_cb.iter().any(|e| matches!(
        e,
        HostEffect::CopyText { text, .. } if text == "another clip"
    )));

    let _ = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "clipboard_toggle_pin".to_string(),
        path: first_path_text.clone(),
    });
    assert!(core.clipboard.get_item(&first_id).is_some_and(|i| i.pinned));

    let save_snip = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "clipboard_save_snippet".to_string(),
        path: first_path_text,
    });
    assert!(save_snip.iter().any(|e| matches!(
        e,
        HostEffect::OpenSettingsWindow(Some(tab)) if tab == "snippets"
    )));
    assert_eq!(
        core.settings_snapshot().pending_snippet_prefill.as_deref(),
        Some("another clip")
    );

    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: "cb ".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 0,
    });
    let unpinned_idx = core
        .results
        .iter()
        .position(|r| r.id != first_id)
        .expect("second unpinned clipboard row");
    core.selected_index = unpinned_idx;
    let unpinned_id = core.results[unpinned_idx].id.clone();
    let _ = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "clipboard_delete".to_string(),
        path: "first line\nsecond line".to_string(),
    });
    assert!(core.clipboard.get_item(&unpinned_id).is_none());

    core.record_system_clipboard_change(303, false, Some("temp unpinned".to_string()), None);
    let _ = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "clipboard_clear".to_string(),
        path: String::new(),
    });
    assert!(core.clipboard.get_item(&first_id).is_some());
    assert_eq!(core.clipboard.items.len(), 1);

    // Snippet context actions: copy_snippet, toggle_snippet_pin, manage_snippets.
    let _ = core.handle_ui_message(UiToHost::SaveSnippet {
        id: None,
        title: "Greeting".to_string(),
        alias: "!hi".to_string(),
        content: "Hello on {{date}}".to_string(),
        pinned_to_home: false,
    });
    let snip_id = core.snippets.all_views()[0].id.clone();
    let copy_snip = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "copy_snippet".to_string(),
        path: snip_id.clone(),
    });
    assert!(copy_snip.iter().any(|e| matches!(
            e,
            HostEffect::CopyText { text, .. } if text.starts_with("Hello on ") && !text.contains("{{date}}")
        )));

    let _ = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "toggle_snippet_pin".to_string(),
        path: snip_id.clone(),
    });
    assert!(
        core.snippets
            .get(&snip_id)
            .is_some_and(|s| s.pinned_to_home)
    );

    let manage_eff = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "manage_snippets".to_string(),
        path: snip_id,
    });
    assert!(manage_eff.iter().any(|e| matches!(
        e,
        HostEffect::OpenSettingsWindow(Some(tab)) if tab == "snippets"
    )));
}

#[test]
fn inline_preview_selection_move_debounces_and_syncs_state_on_non_file_row() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);
    let f1 = temp.0.join("a.docx");
    let f2 = temp.0.join("b.docx");
    fs::write(&f1, b"dummy").unwrap();
    fs::write(&f2, b"dummy").unwrap();

    core.results = vec![
        ResultRow {
            id: "f1".to_string(),
            kind: ResultKind::File,
            title: "a.docx".to_string(),
            subtitle: temp.0.display().to_string(),
            path: Some(f1.display().to_string()),
            availability: Some("local".to_string()),
            category_badge: None,
            icon_data_uri: None,
            symbol: None,
            snippet: None,
            pdf_page: None,
            has_preview: true,
            highlight_ranges: Vec::new(),
            mtime: None,
            size_bytes: None,
        },
        ResultRow {
            id: "f2".to_string(),
            kind: ResultKind::File,
            title: "b.docx".to_string(),
            subtitle: temp.0.display().to_string(),
            path: Some(f2.display().to_string()),
            availability: Some("local".to_string()),
            category_badge: None,
            icon_data_uri: None,
            symbol: None,
            snippet: None,
            pdf_page: None,
            has_preview: true,
            highlight_ranges: Vec::new(),
            mtime: None,
            size_bytes: None,
        },
        ResultRow {
            id: "app1".to_string(),
            kind: ResultKind::App,
            title: "Notepad".to_string(),
            subtitle: "App".to_string(),
            path: None,
            availability: None,
            category_badge: None,
            icon_data_uri: None,
            symbol: None,
            snippet: None,
            pdf_page: None,
            has_preview: false,
            highlight_ranges: Vec::new(),
            mtime: None,
            size_bytes: None,
        },
    ];
    core.selected_index = 0;

    // Direct Ctrl+Y toggle uses debounce_ms = 0 (instant open).
    let open_effs = core.handle_ui_message(UiToHost::ToggleInlinePreview);
    assert!(open_effs.iter().any(|e| matches!(
        e,
        HostEffect::StartPreviewRender {
            floating: false,
            debounce_ms: 0,
            ..
        }
    )));

    // ArrowDown to next file uses debounce_ms > 0 to coalesce rapid Word switching.
    let move_effs = core.handle_ui_message(UiToHost::MoveSelection { delta: 1 });
    assert!(move_effs.iter().any(|e| matches!(
        e,
        HostEffect::StartPreviewRender {
            floating: false,
            debounce_ms: 75,
            ..
        }
    )));

    // ArrowDown onto a non-file row emits Hidden + StateUpdate + ResizePanel so UI never spins.
    let non_file_effs = core.handle_ui_message(UiToHost::MoveSelection { delta: 1 });
    assert!(non_file_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
            state: PreviewUiState::Hidden
        })
    )));
    assert!(
        non_file_effs
            .iter()
            .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::StateUpdate { .. })))
    );
    assert!(
        non_file_effs
            .iter()
            .any(|e| matches!(e, HostEffect::ResizePanel))
    );
}

#[test]
fn m5_rag_scoped_qa_emits_citations_and_citation_preview_jumps_to_pdf_page() {
    let temp = create_smoke_temp_dir().unwrap();
    let project = temp.0.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let pdf_path = project.join("manual.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.4\n").unwrap();
    let pdf_str = pdf_path.to_string_lossy().into_owned();
    let pdf_norm = pdf_str.to_lowercase();

    let mut core = make_host_core(&temp.0);
    let db_path = core.engine.db_path().to_path_buf();
    let _ = lumen::scan(
        &db_path,
        &lumen::Scope {
            roots: vec![project.clone()],
            ..Default::default()
        },
    );
    let writer = rusqlite::Connection::open(&db_path).unwrap();
    let p1 = "Overview page.\n";
    let p2 = "Warranty page: battery replacement is covered for 24 months.\n";
    let full = format!("{p1}{p2}");
    let full_norm = full.to_lowercase();
    writer
            .execute(
                "INSERT OR REPLACE INTO item(id,path,display,kind,availability,name,full,initials,searchable_path,mtime)
                 VALUES(999,?1,'manual.pdf','file','local','manual.pdf','','',?2,500)",
                rusqlite::params![pdf_str, pdf_norm],
            )
            .unwrap();
    writer
        .execute(
            "INSERT OR REPLACE INTO document(id,body,normalized) VALUES(999,?1,?2)",
            rusqlite::params![full, full_norm],
        )
        .unwrap();
    writer
        .execute(
            "INSERT INTO content_fts(rowid,normalized) VALUES(999,?1)",
            rusqlite::params![full_norm],
        )
        .unwrap();
    writer
            .execute(
                "CREATE TABLE IF NOT EXISTS pdf_page(document_id INTEGER NOT NULL, page INTEGER NOT NULL, start_byte INTEGER NOT NULL, end_byte INTEGER NOT NULL, PRIMARY KEY(document_id, page))",
                [],
            )
            .unwrap();
    writer
        .execute(
            "INSERT OR REPLACE INTO pdf_page VALUES(999,1,0,?1),(999,2,?1,?2)",
            rusqlite::params![p1.len() as u32, full.len() as u32],
        )
        .unwrap();
    drop(writer);

    core.settings_mut()
        .ai_providers
        .push(crate::settings::AiProviderConfig {
            id: "local-test".to_string(),
            name: "Local Test".to_string(),
            base_url: "http://127.0.0.1:8000/v1".to_string(),
            model: "qwen3".to_string(),
            api_format: "openai_chat".to_string(),
        });
    core.settings_mut().active_ai_provider_id = Some("local-test".to_string());
    core.scope_stack.push(ScopeBreadcrumb {
        path: project.to_string_lossy().into_owned(),
        name: "project".to_string(),
    });

    let effs = core.handle_ui_message(UiToHost::RunAiPrompt {
        mode: "qa".to_string(),
        text: "How long is battery replacement warranty?".to_string(),
        target_lang: None,
    });
    let found = effs.iter().find_map(|e| match e {
        HostEffect::StartAiPrompt {
            grounded_context,
            citations,
            rag_notice,
            ..
        } => Some((
            grounded_context.clone(),
            citations.clone(),
            rag_notice.clone(),
        )),
        _ => None,
    });
    let (grounded, citations, notice) = found.expect("must emit StartAiPrompt");
    assert!(
        grounded
            .as_deref()
            .unwrap_or("")
            .contains("[1] manual.pdf (P.2)")
    );
    assert_eq!(citations.len(), 1);
    assert_eq!(citations[0].pdf_page, Some(2));
    assert!(notice.is_some());

    let preview_effs = core.handle_ui_message(UiToHost::OpenCitationPreview {
        path: citations[0].path.clone(),
        query: "battery replacement".to_string(),
        pdf_page: citations[0].pdf_page,
    });
    assert!(preview_effs.iter().any(|e| matches!(
        e,
        HostEffect::StartPreviewRender {
            path,
            page: 2,
            floating: false,
            allow_cloud_download: false,
            ..
        } if *path == pdf_str
    )));
    assert!(
        core.ai_card_open,
        "AI card remains open beside citation inline preview"
    );

    // End-to-end UI flow: push_folder_scope -> query_changed("qa ...") -> activate(0)
    // must route to `ai:qa`, skip Lane 2 file search, and retrieve local files even in
    // an UNINDEXED folder with a summary question.
    let unindexed = temp.0.join("notes-unindexed");
    fs::create_dir_all(&unindexed).unwrap();
    fs::write(
        unindexed.join("plan.md"),
        "Sprint 9 goal: ship zero-hydration folder RAG Q&A on Windows and macOS.",
    )
    .unwrap();
    core.ai_card_open = false;
    core.overlay = OverlayState::None;
    core.scope_stack.clear();
    let _ = core.handle_ui_message(UiToHost::PushFolderScope {
        path: unindexed.to_string_lossy().into_owned(),
        name: "notes-unindexed".to_string(),
    });
    let scope_stack = core.scope_stack.clone();
    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: "qa ".to_string(),
        scope_stack: scope_stack.clone(),
        mode: None,
        query_gen: 0,
    });
    assert_eq!(core.results.len(), 1);
    assert_eq!(core.results[0].id, "ai:qa");
    assert!(
        core.results[0].title.contains("notes-unindexed"),
        "scoped bare qa title should mention folder name: {:?}",
        core.results[0].title
    );

    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: "qa 总结一下这个目录的核心内容".to_string(),
        scope_stack: scope_stack.clone(),
        mode: None,
        query_gen: 0,
    });
    assert_eq!(core.results.len(), 1);
    assert_eq!(core.results[0].id, "ai:qa");
    assert!(
        crate::search::plan_lane2_query(
            &crate::search::QueryState {
                query: "qa 总结一下这个目录的核心内容".to_string(),
                scope_stack,
                mode: None,
            },
            &core.settings,
            None
        )
        .is_none(),
        "Lane 2 file search must not run for folder-scoped qa queries"
    );

    let activate_effs = core.handle_ui_message(UiToHost::Activate {
        index: 0,
        alternate: false,
        expected_id: None,
        results_gen: None,
    });
    let (unidx_grounded, unidx_cites) = activate_effs
        .iter()
        .find_map(|e| match e {
            HostEffect::StartAiPrompt {
                grounded_context,
                citations,
                ..
            } => Some((grounded_context.clone(), citations.clone())),
            _ => None,
        })
        .expect("activating scoped ai:qa row must emit StartAiPrompt");
    assert_eq!(unidx_cites.len(), 1);
    assert_eq!(unidx_cites[0].name, "plan.md");
    assert!(
        unidx_grounded
            .as_deref()
            .unwrap_or("")
            .contains("zero-hydration folder RAG")
    );

    // Folder with only scanned PDF (empty text layer) + image yields a directory inventory citation
    // and clicking the citation opens the folder instead of failing preview.
    let media_dir = temp.0.join("scanned-rag-dir");
    fs::create_dir_all(&media_dir).unwrap();
    fs::write(media_dir.join("scan-cert.pdf"), b"%PDF-1.4\n%%EOF\n").unwrap();
    fs::write(media_dir.join("photo.jpg"), b"\xff\xd8\xff\xd9").unwrap();
    core.ai_card_open = false;
    core.scope_stack.clear();
    let _ = core.handle_ui_message(UiToHost::PushFolderScope {
        path: media_dir.to_string_lossy().into_owned(),
        name: "scanned-rag-dir".to_string(),
    });
    let inv_effs = core.handle_ui_message(UiToHost::RunAiPrompt {
        mode: "qa".to_string(),
        text: "总结一下目录内容".to_string(),
        target_lang: None,
    });
    let (inv_grounded, inv_cites) = inv_effs
        .iter()
        .find_map(|e| match e {
            HostEffect::StartAiPrompt {
                grounded_context,
                citations,
                ..
            } => Some((grounded_context.clone(), citations.clone())),
            _ => None,
        })
        .expect("scanned/image folder RAG must emit StartAiPrompt");
    assert_eq!(inv_cites.len(), 1);
    assert_eq!(inv_cites[0].name, "scanned-rag-dir");
    assert!(
        inv_grounded
            .as_deref()
            .unwrap_or("")
            .contains("scan-cert.pdf")
    );
    let dir_click_effs = core.handle_ui_message(UiToHost::OpenCitationPreview {
        path: inv_cites[0].path.clone(),
        query: "总结一下目录内容".to_string(),
        pdf_page: None,
    });
    assert!(
        dir_click_effs.iter().any(|e| matches!(
            e,
            HostEffect::PerformShellAction { action_id, .. } if action_id == "open"
        )),
        "clicking a directory inventory citation must open the folder"
    );

    // Empty folder yields an explicit rag_notice rather than silent fallback.
    let empty_dir = temp.0.join("empty-rag-dir");
    fs::create_dir_all(&empty_dir).unwrap();
    core.ai_card_open = false;
    core.scope_stack.clear();
    let _ = core.handle_ui_message(UiToHost::PushFolderScope {
        path: empty_dir.to_string_lossy().into_owned(),
        name: "empty-rag-dir".to_string(),
    });
    let empty_effs = core.handle_ui_message(UiToHost::RunAiPrompt {
        mode: "qa".to_string(),
        text: "总结一下".to_string(),
        target_lang: None,
    });
    let empty_notice = empty_effs.iter().find_map(|e| match e {
        HostEffect::StartAiPrompt {
            grounded_context,
            citations,
            rag_notice,
            ..
        } => {
            assert!(grounded_context.is_none());
            assert!(citations.is_empty());
            rag_notice.clone()
        }
        _ => None,
    });
    assert!(
        empty_notice
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty()),
        "empty folder RAG must surface an explicit notice"
    );
}

#[test]
fn issue_31_run_as_admin_context_menu_dispatch_and_placeholder_guard() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);
    let ps_path = r"C:\Users\alice\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Windows PowerShell\Windows PowerShell.lnk";
    core.results = vec![ResultRow {
        id: "app:powershell".to_string(),
        kind: ResultKind::App,
        title: "Windows PowerShell".to_string(),
        subtitle: "App".to_string(),
        path: Some(ps_path.to_string()),
        category_badge: Some("App".to_string()),
        availability: None,
        icon_data_uri: None,
        symbol: None,
        snippet: None,
        pdf_page: None,
        has_preview: false,
        highlight_ranges: Vec::new(),
        mtime: None,
        size_bytes: None,
    }];
    core.selected_index = 0;

    let menu = core.handle_ui_message(UiToHost::OpenContextMenuAt {
        index: 0,
        expected_id: None,
        results_gen: None,
    });
    assert!(
            menu.iter().any(|e| matches!(
                e,
                HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items })
                    if items.iter().any(|i| i.id == "run_as_admin" && i.shortcut.as_deref() == Some("Ctrl+Shift+Enter"))
            )),
            "right-clicking PowerShell app must expose run_as_admin context action"
        );

    let run_effs = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "run_as_admin".to_string(),
        path: ps_path.to_string(),
    });
    assert!(
        run_effs.iter().any(|e| matches!(e, HostEffect::HidePanel)),
        "run_as_admin must hide the launcher panel before UAC"
    );
    assert!(
        run_effs.iter().any(|e| matches!(
            e,
            HostEffect::PerformShellAction { action_id, path }
                if action_id == "run_as_admin" && path == ps_path
        )),
        "run_as_admin must dispatch PerformShellAction(run_as_admin)"
    );

    // Online-only cloud placeholder executable MUST be blocked with an error toast, never hydrated.
    let cloud_exe = r"C:\Users\alice\OneDrive\setup.exe";
    core.results = vec![ResultRow {
        id: cloud_exe.to_string(),
        kind: ResultKind::File,
        title: "setup.exe".to_string(),
        subtitle: r"C:\Users\alice\OneDrive".to_string(),
        path: Some(cloud_exe.to_string()),
        category_badge: Some("File".to_string()),
        availability: Some("placeholder".to_string()),
        icon_data_uri: None,
        symbol: None,
        snippet: None,
        pdf_page: None,
        has_preview: false,
        highlight_ranges: Vec::new(),
        mtime: None,
        size_bytes: None,
    }];
    core.selected_index = 0;
    let blocked = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "run_as_admin".to_string(),
        path: cloud_exe.to_string(),
    });
    assert!(
        !blocked
            .iter()
            .any(|e| matches!(e, HostEffect::PerformShellAction { .. })),
        "cloud placeholder executable must never trigger PerformShellAction(run_as_admin)"
    );
    assert!(
        blocked.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
        )),
        "blocked placeholder run_as_admin must surface an error toast"
    );
}

#[test]
fn pr42_open_in_ai_lazy_submenu_back_and_copy_path_dispatch() {
    let root = std::env::temp_dir().join(format!("lumen-pr42-ai-submenu-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project_dir = root.join("demo-project");
    std::fs::create_dir_all(&project_dir).unwrap();
    let readme = project_dir.join("README.md");
    std::fs::write(&readme, b"# demo\n").unwrap();

    let mut core = make_host_core(&root);
    core.settings_mut().locale = Some("zh-Hans".to_string());
    core.locale = "zh-Hans".to_string();
    let readme_str = readme.to_string_lossy().into_owned();
    core.results = vec![ResultRow {
        id: readme_str.clone(),
        kind: ResultKind::File,
        title: "README.md".to_string(),
        subtitle: project_dir.to_string_lossy().into_owned(),
        path: Some(readme_str.clone()),
        category_badge: Some("Markdown".to_string()),
        availability: None,
        icon_data_uri: None,
        symbol: None,
        snippet: None,
        pdf_page: None,
        has_preview: true,
        highlight_ranges: Vec::new(),
        mtime: None,
        size_bytes: None,
    }];
    core.selected_index = 0;

    // 1. Main Ctrl+K menu shows a single lazy `open_in_ai_menu` entry instead of bloating top-level rows.
    let main_menu = core.handle_ui_message(UiToHost::OpenContextMenuAt {
        index: 0,
        expected_id: None,
        results_gen: None,
    });
    assert!(
        main_menu.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items })
                if items.iter().any(|i| i.id == "open_in_ai_menu" && i.label == "在 AI 工具中打开…")
                    && !items.iter().any(|i| i.id.starts_with("open_in_ai:"))
        )),
        "main context menu must show a single lazy open_in_ai_menu entry"
    );

    // 2. Activating `open_in_ai_menu` opens the secondary menu with `← 返回` at index 0.
    let sub_menu = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "open_in_ai_menu".to_string(),
        path: readme_str.clone(),
    });
    assert!(
        sub_menu.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items })
                if items.first().is_some_and(|i| i.id == "open_in_ai_back" && i.label == "← 返回")
        )),
        "open_in_ai_menu must open secondary menu starting with ← 返回"
    );

    // 3. Activating `open_in_ai_back` restores the original main context menu.
    let back_menu = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "open_in_ai_back".to_string(),
        path: readme_str.clone(),
    });
    assert!(
        back_menu.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items })
                if items.iter().any(|i| i.id == "open_in_ai_menu")
        )),
        "open_in_ai_back must restore main context menu"
    );

    // 4. Desktop copy-path AI client (`antigravity-app`) copies parent directory via internal CopyText + dispatches shell action.
    let launch_effs = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "open_in_ai:antigravity-app".to_string(),
        path: readme_str.clone(),
    });
    assert!(
        launch_effs.iter().any(|e| matches!(
            e,
            HostEffect::CopyText { text, .. }
                if text.as_str() == project_dir.to_string_lossy().as_ref()
        )),
        "copy-path desktop AI tool must copy target parent directory via internal CopyText"
    );
    assert!(
        launch_effs.iter().any(|e| matches!(
            e,
            HostEffect::PerformShellAction { action_id, path }
                if action_id == "open_in_ai:antigravity-app" && path.as_str() == readme_str.as_str()
        )),
        "open_in_ai:antigravity-app must dispatch PerformShellAction"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn panel_anchor_preserves_center_after_resolution_and_scale_change() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);
    let monitor = "monitor:external";
    // Drag centered on the left-hand monitor at 150%, 80 DIP from the work-area top.
    let first = (-1920, -100, 0, 980);
    let x = -960 - scale_logical_px(core.current_logical_size().0, 144) / 2;
    assert!(
        core.save_panel_position_anchor(monitor, (x, 20, 1020), first, 144)
            .is_empty()
    );
    let second = (100, 40, 2660, 1480);
    let (restored_x, restored_y, width, _) =
        core.restored_panel_rect(monitor, "display:4", second, 120);
    assert_eq!((restored_x + width / 2, restored_y), (1380, 140));
    let saved = WinSettings::load(&temp.0.join("settings.json")).unwrap();
    let anchor = &saved.saved_panel_positions[monitor];
    assert_eq!(anchor.center_x_ppm, Some(500_000));
    // Reopen with a different panel width and a 175% monitor.
    let (wide_x, top) = anchor.panel_origin(second, 168, 1505);
    assert_eq!((wide_x + 1505 / 2, top), (1380, 180));
    let odd_width = SavedPanelPosition::from_panel((wide_x, top, 1505), second, 168, monitor);
    assert_eq!(odd_width.panel_origin(second, 168, 1505), (wide_x, top));
    assert_eq!(
        core.restored_panel_rect(monitor, "display:8", first, 144).0,
        x
    );
    // A small work area cannot be overflowed by a fixed minimum size.
    assert_eq!(
        compute_panel_window_rect((-200, -70, 0, 80), (680, 400), 192),
        (-200, -70, 200, 150)
    );

    // Restore an old monitor without synchronously persisting a migration on wake.
    let fallback = "display:4";
    let stable = "monitor:legacy";
    assert!(core.save_panel_position(fallback, 620, 40).is_empty());
    let initial = (0, 0, 1920, 1080);
    assert_eq!(
        core.restored_panel_rect(stable, fallback, initial, 96).0,
        620
    );
    assert!(core.saved_panel_position(fallback).is_none());
    let persisted = WinSettings::load(&temp.0.join("settings.json")).unwrap();
    assert!(persisted.saved_panel_positions.contains_key(fallback));
    assert!(!persisted.saved_panel_positions.contains_key(stable));
    // Same monitor with a different adapter name moves to the left at 150%.
    let (left, top, width, _) =
        core.restored_panel_rect(stable, "display:6", (-2560, -100, 0, 1340), 144);
    assert_eq!((left + width / 2, top), (-1280, -40));
    assert!(core.save_panel_position("display:1", 123, 456).is_empty());
    let saved = WinSettings::load(&temp.0.join("settings.json")).unwrap();
    assert_eq!(
        saved.saved_panel_positions[stable].center_x_ppm,
        Some(500_000)
    );
    assert!(!saved.saved_panel_positions.contains_key(fallback));
    core.clear_panel_position(stable);
    assert!(core.saved_panel_position(stable).is_none());
}

#[test]
fn per_monitor_panel_positions_restore_resize_and_reset_isolated() {
    let root = std::env::temp_dir().join(format!("lumen-win-pos-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    let mut core = make_host_core(&root);
    let mon1 = r"display:\\.\DISPLAY1";
    let mon2 = r"display:\\.\DISPLAY2";

    let save1 = core.save_panel_position(mon1, 120, 160);
    assert!(save1.is_empty());
    let save2 = core.save_panel_position(mon2, 2240, 210);
    assert!(save2.is_empty());

    assert_eq!(core.saved_panel_position(mon1), Some((120, 160)));
    assert_eq!(core.saved_panel_position(mon2), Some((2240, 210)));

    // Restoring clamps saved positions safely inside target monitor work area.
    assert_eq!(
        compute_restored_panel_rect((0, 0, 1920, 1040), Some((120, 160)), (680, 400), 96),
        (120, 160, 680, 400)
    );
    assert_eq!(
        compute_restored_panel_rect((1920, 0, 3840, 1040), Some((5000, 210)), (680, 400), 96),
        (3840 - 680, 210, 680, 400)
    );

    // Resizing from 680 -> 860 preserves dragged horizontal center and clamps inside rcWork.
    // Center = 120 + 680 / 2 = 460 -> new left = 460 - 860 / 2 = 30.
    assert_eq!(
        compute_resized_window_rect((0, 0, 1920, 1040), Some((120, 160, 680)), (860, 460), 96),
        (30, 160, 860, 460)
    );
    // Dragged near left edge (x=20): center = 360 -> 360 - 430 = -70 -> clamps to work.left (0).
    assert_eq!(
        compute_resized_window_rect((0, 0, 1920, 1040), Some((20, 160, 680)), (860, 460), 96),
        (0, 160, 860, 460)
    );
    // Shrinking back from 860 -> 680 preserves center around x + 430.
    assert_eq!(
        compute_resized_window_rect((0, 0, 1920, 1040), Some((30, 160, 860)), (680, 400), 96),
        (120, 160, 680, 400)
    );

    // Resetting mon1 leaves mon2 untouched and persists cleanly.
    let _ = core.clear_panel_position(mon1);
    assert_eq!(core.saved_panel_position(mon1), None);
    assert_eq!(core.saved_panel_position(mon2), Some((2240, 210)));
    let reloaded = WinSettings::load(root.join("settings.json").as_path()).unwrap();
    assert!(!reloaded.saved_panel_positions.contains_key(mon1));
    assert_eq!(
        reloaded.saved_panel_positions.get(mon2),
        Some(&SavedPanelPosition::legacy(2240, 210))
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn start_file_drag_blocks_cloud_placeholder_and_allows_resident_file() {
    let root = std::env::temp_dir().join(format!("lumen-win-drag-core-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let local_file = root.join("design.pdf");
    std::fs::write(&local_file, b"%PDF-1.4\n").unwrap();
    let cloud_file = root.join("cloud-spec.pdf");
    std::fs::write(&cloud_file, b"stub").unwrap();

    let mut core = make_host_core(&root);
    core.results = vec![
        ResultRow {
            id: "local-1".to_string(),
            title: "design.pdf".to_string(),
            subtitle: root.to_string_lossy().into_owned(),
            path: Some(local_file.to_string_lossy().into_owned()),
            kind: ResultKind::File,
            availability: Some("local".to_string()),
            category_badge: Some("PDF".to_string()),
            icon_data_uri: None,
            symbol: Some("doc".to_string()),
            snippet: None,
            pdf_page: None,
            has_preview: true,
            highlight_ranges: Vec::new(),
            mtime: None,
            size_bytes: None,
        },
        ResultRow {
            id: "cloud-1".to_string(),
            title: "cloud-spec.pdf".to_string(),
            subtitle: root.to_string_lossy().into_owned(),
            path: Some(cloud_file.to_string_lossy().into_owned()),
            kind: ResultKind::File,
            availability: Some("placeholder".to_string()),
            category_badge: Some("Cloud".to_string()),
            icon_data_uri: None,
            symbol: Some("doc".to_string()),
            snippet: None,
            pdf_page: None,
            has_preview: false,
            highlight_ranges: Vec::new(),
            mtime: None,
            size_bytes: None,
        },
    ];

    let ok_effs = core.handle_ui_message(UiToHost::StartFileDrag {
        index: 0,
        expected_id: None,
        results_gen: None,
        paths: Vec::new(),
    });
    assert!(
        ok_effs
            .iter()
            .any(|e| matches!(e, HostEffect::StartFileDrag { path } if path == &local_file)),
        "resident file must emit HostEffect::StartFileDrag"
    );

    let cloud_effs = core.handle_ui_message(UiToHost::StartFileDrag {
        index: 1,
        expected_id: None,
        results_gen: None,
        paths: Vec::new(),
    });
    assert!(
        !cloud_effs
            .iter()
            .any(|e| matches!(e, HostEffect::StartFileDrag { .. })),
        "cloud placeholder MUST NOT emit StartFileDrag"
    );
    assert!(cloud_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
    )));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn migration_bundle_imports_and_exports_custom_quicklinks_roundtrip() {
    let root = std::env::temp_dir().join(format!("lumen-win-mig-ql-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    let mut core = make_host_core(&root);
    let import_path = root.join("raycast-quicklinks.json");
    std::fs::write(
        &import_path,
        r#"[
              {"name":"Rust Docs","link":"https://docs.rs/?q={query}","keyword":"rs"},
              {"name":"Bad JS","link":"javascript:alert(1)","keyword":"evil"}
            ]"#,
    )
    .unwrap();

    let effs = core.handle_ui_message(UiToHost::ImportMigration {
        path: Some(import_path.to_string_lossy().into_owned()),
    });
    assert!(
        effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast { message, is_error: false })
                if message.contains("1 quicklinks") || message.contains("1 条快捷")
        )),
        "toast was: {effs:?}"
    );
    assert_eq!(core.settings.custom_quicklinks.len(), 1);
    assert_eq!(core.settings.custom_quicklinks[0].keyword, "rs");

    let export_path = root.join("exported-bundle.json");
    let exp_effs = core.handle_ui_message(UiToHost::ExportConfigBundle {
        path: Some(export_path.to_string_lossy().into_owned()),
    });
    assert!(exp_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast {
            is_error: false,
            ..
        })
    )));
    let exported = lumen::migrate::import_auto(&export_path).expect("parse exported bundle");
    assert_eq!(exported.quicklinks.len(), 1);
    assert_eq!(exported.quicklinks[0].keyword, "rs");
    assert_eq!(
        exported.quicklinks[0].url_template,
        "https://docs.rs/?q={query}"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn pi_agent_host_core_sessions_memory_skills_promote_and_ai_command() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);

    // 1. Unified `ai` command resolves identically to `qa` alias.
    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: "ai inspect current workspace".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 0,
    });
    assert!(
        core.results.iter().any(|r| r.id == "ai:qa"),
        "`ai <prompt>` must present the ai:qa command row"
    );

    // 2. Saving a provider with Anthropic Messages format propagates into active_agent_provider.
    let _ = core.handle_ui_message(UiToHost::SaveAiProvider {
        id: Some("claude-local".to_string()),
        name: "Anthropic Proxy".to_string(),
        base_url: "http://127.0.0.1:8787/v1".to_string(),
        model: "claude-test".to_string(),
        api_format: Some("anthropic_messages".to_string()),
        api_key: Some("sk-ant-test".to_string()),
        clear_api_key: false,
        set_active: true,
    });
    let active = core
        .active_agent_provider()
        .expect("active_agent_provider should resolve");
    assert_eq!(
        active.api_format,
        lumen::agent::types::ProviderApiFormat::AnthropicMessages
    );
    assert_eq!(active.api_key.as_deref(), Some("sk-ant-test"));

    // 3. OpenAgentWindow emits HostEffect::OpenAgentWindow.
    let open_effs = core.handle_ui_message(UiToHost::OpenAgentWindow {
        initial_prompt: None,
    });
    assert!(
        open_effs
            .iter()
            .any(|e| matches!(e, HostEffect::OpenAgentWindow { .. }))
    );

    // 4. Transparent file-based MEMORY.md and skills/*.md roundtrip via AgentRpc.
    let save_mem = core.handle_ui_message(UiToHost::AgentRpc {
        request_id: "r-mem".to_string(),
        payload_json: serde_json::json!({
            "op": "save_memory",
            "content": "- Prefer ripgrep and concise Chinese summaries"
        })
        .to_string(),
    });
    assert!(save_mem.iter().any(|e| matches!(
        e,
        HostEffect::SendToAgent(HostToUi::AgentRpcReply { request_id, error: None, .. })
            if request_id == "r-mem"
    )));
    let get_mem = core.handle_ui_message(UiToHost::AgentRpc {
        request_id: "r-mem-get".to_string(),
        payload_json: serde_json::json!({ "op": "get_memory" }).to_string(),
    });
    assert!(get_mem.iter().any(|e| matches!(
        e,
        HostEffect::SendToAgent(HostToUi::AgentRpcReply {
            request_id,
            result_json: Some(raw),
            error: None
        }) if request_id == "r-mem-get" && raw.contains("ripgrep")
    )));

    let save_skill = core.handle_ui_message(UiToHost::AgentRpc {
        request_id: "r-skill".to_string(),
        payload_json: serde_json::json!({
            "op": "save_skill",
            "slug": "rust-check",
            "title": "Rust Check",
            "description": "Run fmt and clippy",
            "body": "Run cargo fmt --check && cargo clippy."
        })
        .to_string(),
    });
    assert!(save_skill.iter().any(|e| matches!(
        e,
        HostEffect::SendToAgent(HostToUi::AgentRpcReply { request_id, error: None, .. })
            if request_id == "r-skill"
    )));

    // 5. PromoteQaToAgent persists transient snapshot into agent.db and opens AI window.
    core.set_last_transient_qa(Some(lumen::agent::types::TransientTurnSnapshot {
        prompt: "Summarize project structure".to_string(),
        answer: "The workspace contains src/, app/, and windows/.".to_string(),
        workspace_dir: Some(temp.0.to_string_lossy().into_owned()),
        provider_id: Some("claude-local".to_string()),
        model_id: Some("claude-test".to_string()),
        citations: Vec::new(),
        tool_runs: Vec::new(),
    }));
    let promote_effs = core.handle_ui_message(UiToHost::PromoteQaToAgent);
    assert!(
        promote_effs.iter().any(|e| matches!(
            e,
            HostEffect::OpenAgentWindow {
                select_session_id: Some(_),
                ..
            }
        )),
        "PromoteQaToAgent must open the AI window with the promoted session_id"
    );
    let list_sess = core.handle_ui_message(UiToHost::AgentRpc {
        request_id: "r-sess".to_string(),
        payload_json: serde_json::json!({ "op": "list_sessions" }).to_string(),
    });
    assert!(list_sess.iter().any(|e| matches!(
        e,
        HostEffect::SendToAgent(HostToUi::AgentRpcReply {
            request_id,
            result_json: Some(raw),
            error: None
        }) if request_id == "r-sess" && raw.contains("Summarize project structure")
    )));

    // 6. AgentSetApprovalPolicy, AgentSetThinkingLevel, and AgentSelectModel persist and surface in AgentInitState.
    let _ = core.handle_ui_message(UiToHost::AgentSetApprovalPolicy {
        policy: "auto_all".to_string(),
    });
    let _ = core.handle_ui_message(UiToHost::AgentSetThinkingLevel {
        level: "off".to_string(),
    });
    let _ = core.handle_ui_message(UiToHost::AgentSelectModel {
        provider_id: Some("claude-local".to_string()),
        model_override: Some("claude-opus".to_string()),
    });
    assert_eq!(core.settings.agent_approval_policy, "auto_all");
    assert_eq!(core.settings.agent_thinking_level, "off");
    assert_eq!(core.active_agent_provider().unwrap().model, "claude-opus");
    let ready_effs = core.handle_ui_message(UiToHost::AgentWindowReady);
    assert!(ready_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToAgent(HostToUi::AgentInitState {
            approval_policy,
            thinking_level,
            selected_provider_id,
            selected_model_override,
            ..
        }) if approval_policy == "auto_all"
            && thinking_level == "off"
            && selected_provider_id.as_deref() == Some("claude-local")
            && selected_model_override.as_deref() == Some("claude-opus")
    )));

    core.shutdown_agent_runtime();
}

#[test]
fn script_argument_prompt_emits_resize_panel_and_expands_height() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);
    let script_dir = temp.0.join("scripts");
    std::fs::create_dir_all(&script_dir).unwrap();
    std::fs::write(
            script_dir.join("greet.ps1"),
            "# @lumen.title Greet User\n# @lumen.alias greet\n# @lumen.argument1 Name\nWrite-Output $args[0]\n",
        )
        .unwrap();
    core.update_scripts_catalog(ScriptCatalog::scan(Some(&script_dir)));

    let base_h = core.current_logical_size().1;
    let script_id = core.scripts.entries()[0].id.clone();
    let effects = core.handle_run_script(&script_id);
    assert!(
        effects.iter().any(|e| matches!(e, HostEffect::ResizePanel)),
        "ScriptArgumentPrompt must emit HostEffect::ResizePanel"
    );
    assert!(effects.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::ScriptArgumentPrompt { .. })
    )));
    let prompt_h = core.current_logical_size().1;
    assert!(
        prompt_h >= base_h,
        "panel logical height should accommodate ScriptArgumentPrompt ({prompt_h} >= {base_h})"
    );
}

#[test]
fn state_update_rewrites_png_data_uris_to_virtual_icon_urls() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);
    let png_bytes = build_minimal_png(4, 4);
    let data_uri = format!(
        "data:image/png;base64,{}",
        lumen_domain::crypto::base64_encode(&png_bytes)
    );
    core.results.push(ResultRow {
        id: "app:virtual-icon-test".to_string(),
        title: "Test App".to_string(),
        subtitle: "C:\\Apps\\Test.exe".to_string(),
        path: Some("C:\\Apps\\Test.exe".to_string()),
        kind: ResultKind::App,
        availability: None,
        category_badge: None,
        icon_data_uri: Some(data_uri),
        symbol: None,
        snippet: None,
        pdf_page: None,
        has_preview: false,
        highlight_ranges: Vec::new(),
        mtime: None,
        size_bytes: None,
    });

    let HostToUi::StateUpdate { results, .. } = core.state_update_message() else {
        panic!("expected StateUpdate");
    };
    let row = results
        .iter()
        .find(|r| r.id == "app:virtual-icon-test")
        .expect("row present");
    let icon_url = row.icon_data_uri.as_deref().expect("virtual icon url");
    assert!(
        icon_url.starts_with(&format!("{PREVIEW_ORIGIN}/icon/")),
        "expected virtual icon URL, got {icon_url}"
    );
    let resp =
        crate::webview::resolve_virtual_request_lazy(icon_url, None, &core.preview_registry());
    assert_eq!(resp.status, 200);
    assert_eq!(resp.body, png_bytes);
}

#[test]
fn windows_parity_natural_question_multi_file_agent_and_onboarding_lifecycle() {
    let temp = create_smoke_temp_dir().unwrap();
    let fresh_settings_path = temp.0.join("fresh-settings.json");
    let fresh_settings = WinSettings::load(&fresh_settings_path).unwrap();
    assert!(
        !fresh_settings.onboarding_completed,
        "fresh nonexistent settings file should enable first-run onboarding"
    );

    let db_path = temp.0.join("fresh-index.sqlite");
    let engine = EngineHandle::open(&db_path).unwrap();
    let mut core = HostCore::new(
        engine,
        AppCatalog::default(),
        fresh_settings,
        fresh_settings_path.clone(),
        Box::new(SmokeMockDialog::default()),
        false,
        "zh-CN".to_string(),
    );
    assert!(core.should_show_onboarding());
    let onboarding_h = core.current_logical_size().1;
    assert!(onboarding_h >= 268 + PanelGeometry::HEADER_HEIGHT + PanelGeometry::FOOTER_HEIGHT);

    // Complete onboarding with a real folder + Ollama preset.
    let docs = temp.0.join("Docs");
    std::fs::create_dir_all(&docs).unwrap();
    let complete_effs = core.handle_ui_message(UiToHost::CompleteOnboarding {
        content_folders: vec![docs.to_string_lossy().into_owned()],
        ai_preset: Some("ollama".to_string()),
    });
    assert!(!core.should_show_onboarding());
    assert!(core.settings.onboarding_completed);
    assert_eq!(core.settings.ai_providers.len(), 1);
    assert_eq!(
        core.settings.ai_providers[0].base_url,
        "http://127.0.0.1:11434/v1"
    );
    assert!(
        complete_effs
            .iter()
            .any(|e| matches!(e, HostEffect::ApplyIndexScope(s) if s.content_roots.len() == 1))
    );

    // Natural-language question appends trailing QuickAnswer row; filenames and filters do not.
    assert!(crate::search::looks_like_natural_question(
        "帮我总结这份报告"
    ));
    assert!(crate::search::looks_like_natural_question(
        "How does hybrid RRF work?"
    ));
    assert!(!crate::search::looks_like_natural_question("report.pdf"));
    assert!(!crate::search::looks_like_natural_question(
        "s:>10mb report?"
    ));
    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: "帮我总结这份报告".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 0,
    });
    assert!(
        core.results
            .last()
            .is_some_and(|r| r.id == "ai:nl-suggest" && r.kind == ResultKind::QuickAnswer),
        "natural question must append trailing ai:nl-suggest row"
    );

    // AskAgentWithFiles opens Agent window with deduplicated files + draft prompt when prompt is None.
    let ask_effs = core.handle_ui_message(UiToHost::AskAgentWithFiles {
        paths: vec![
            r"C:\Docs\a.pdf".to_string(),
            r"c:\docs\a.pdf".to_string(),
            r"C:\Docs\b.md".to_string(),
        ],
        prompt: None,
    });
    assert!(ask_effs.iter().any(|e| matches!(
        e,
        HostEffect::OpenAgentWindow {
            initial_prompt: None,
            draft_prompt: Some(draft),
            attached_files,
            ..
        } if attached_files.len() == 2 && draft.contains("@a.pdf") && draft.contains("@b.md")
    )));
    let ready_effs = core.handle_ui_message(UiToHost::AgentWindowReady);
    assert!(ready_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToAgent(HostToUi::AgentInitState {
            draft_prompt: Some(draft),
            ..
        }) if draft.contains("@a.pdf")
    )));
}

#[test]
fn instant_show_skips_sync_probes_enforces_generation_and_retries_cold_selection_on_ai_action() {
    let root = std::env::temp_dir().join(format!("lumen-win-instant-show-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    let mut core = make_host_core(&root);
    let (gen1, init_effs) = core.prepare_for_instant_show(0x1234, None);
    assert!(gen1 >= 1);
    assert!(
        init_effs
            .iter()
            .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::StateUpdate { .. })))
    );
    assert!(core.captured_context.is_none());
    assert!(core.active_dialog.is_none());

    // Async probe result matching gen1 progressively populates context and Quick Switch dialog.
    let dialog = DialogContext {
        hwnd: 0x1234,
        process_id: 99,
        app_name: "Notepad".to_string(),
        kind: DialogKind::Open,
    };
    let explorer = vec![QuickSwitchFolder {
        name: "Projects".to_string(),
        path: root.to_string_lossy().into_owned(),
        pinned: false,
    }];
    let ctx = CapturedContext::SelectedText {
        text: "Hello async selection".to_string(),
        app_name: Some("Chrome".to_string()),
        can_replace: false,
    };
    let merged_effs = core.apply_async_show_probe(
        gen1,
        Some(ctx.clone()),
        Some(dialog.clone()),
        explorer.clone(),
        None,
    );
    assert!(
        merged_effs
            .iter()
            .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::StateUpdate { .. })))
    );
    assert_eq!(core.captured_context.as_deref(), Some(&ctx));
    assert_eq!(core.active_dialog, Some(dialog));
    assert_eq!(core.quick_switch_folders.len(), 1);

    // Next show bumps generation; stale gen1 probe must be silently dropped.
    let (gen2, _) = core.prepare_for_instant_show(0x5678, None);
    assert!(gen2 > gen1);
    let stale_effs = core.apply_async_show_probe(
        gen1,
        Some(CapturedContext::SelectedText {
            text: "stale".to_string(),
            app_name: None,
            can_replace: false,
        }),
        None,
        Vec::new(),
        None,
    );
    assert!(stale_effs.is_empty());
    assert!(core.captured_context.is_none());

    // Stripping context blocks a late probe for the same generation from resurrecting it.
    let _ = core.handle_ui_message(UiToHost::StripCapturedContext);
    let late_after_strip = core.apply_async_show_probe(
        gen2,
        Some(CapturedContext::SelectedText {
            text: "resurrected".to_string(),
            app_name: None,
            can_replace: false,
        }),
        None,
        Vec::new(),
        None,
    );
    assert!(late_after_strip.is_empty());
    assert!(core.captured_context.is_none());

    // Explicit translate action when passive fast probe was empty emits RetryColdSelectionForAiPrompt once.
    let (gen3, _) = core.prepare_for_instant_show(0x9999, None);
    let retry_effs = core.handle_ui_message(UiToHost::RunAiPrompt {
        mode: "translate".to_string(),
        text: String::new(),
        target_lang: Some("zh-Hans".to_string()),
    });
    assert!(
        retry_effs.iter().any(|e| matches!(
            e,
            HostEffect::RetryColdSelectionForAiPrompt {
                generation,
                foreground_hwnd: 0x9999,
                mode,
                ..
            } if *generation == gen3 && mode == "translate"
        )),
        "expected RetryColdSelectionForAiPrompt, got {retry_effs:?}"
    );

    // Delivering a cold-woken selection runs the AI prompt without looping.
    let after_cold = core.apply_cold_selection_retry_for_ai(
        gen3,
        Some(CapturedContext::SelectedText {
            text: "Cold woken Chromium text".to_string(),
            app_name: Some("Chrome".to_string()),
            can_replace: false,
        }),
        "translate".to_string(),
        String::new(),
        Some("zh-Hans".to_string()),
    );
    assert!(
        !after_cold
            .iter()
            .any(|e| matches!(e, HostEffect::RetryColdSelectionForAiPrompt { .. })),
        "cold retry must never loop"
    );
    assert!(
        after_cold.iter().any(
            |e| matches!(e, HostEffect::SendToUi(HostToUi::AiStreamUpdate(_)))
                || matches!(e, HostEffect::StartAiPrompt { .. })
        ),
        "cold retry should proceed with AI prompt execution, got {after_cold:?}"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn search_hot_path_emits_lightweight_results_update_and_registers_clipboard_images_lazily() {
    let raw_root =
        std::env::temp_dir().join(format!("lumen-win-results-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&raw_root);
    std::fs::create_dir_all(&raw_root).unwrap();
    let root = std::fs::canonicalize(&raw_root).unwrap_or(raw_root);

    let mut core = make_host_core(&root);
    // Attach a large 16 KiB captured_context to ensure hot-path keystroke IPC never clones/serializes it.
    let big_ctx = CapturedContext::SelectedText {
        text: "X".repeat(16 * 1024),
        app_name: Some("Editor".to_string()),
        can_replace: true,
    };
    let _ = core.prepare_for_instant_show(0x2222, Some(big_ctx));

    let q_effs = core.handle_ui_message(UiToHost::QueryChanged {
        query: "budget".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 0,
    });
    assert!(
        !q_effs
            .iter()
            .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::StateUpdate { .. }))),
        "keystroke QueryChanged must not emit full StateUpdate"
    );
    let results_msg = q_effs
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(msg @ HostToUi::ResultsUpdate { .. }) => Some(msg),
            _ => None,
        })
        .expect("QueryChanged must emit lightweight ResultsUpdate");
    let wire_json = serde_json::to_string(results_msg).unwrap();
    assert!(wire_json.contains("\"type\":\"results_update\""));
    assert!(!wire_json.contains("captured_context"));
    assert!(!wire_json.contains("pinned_snippets"));
    assert!(!wire_json.contains("clipboard_items"));

    // Lane 2 ResultsReady also emits lightweight ResultsUpdate rather than full StateUpdate.
    let cur_gen = core.search_gen_handle().load(Ordering::Acquire);
    let lane2_effs = core.handle_search_worker_event(SearchWorkerEvent::ResultsReady {
        generation: cur_gen,
        rows: Vec::new(),
        diagnostic: None,
    });
    assert!(
        !lane2_effs
            .iter()
            .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::StateUpdate { .. })))
    );
    assert!(
        lane2_effs
            .iter()
            .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::ResultsUpdate { .. })))
    );

    // Clipboard image registration must store only a resident path reference (zero eager bytes in registry).
    let _ = core.handle_ui_message(UiToHost::SetClipboardConfig {
        enabled: true,
        limit: 50,
    });
    let clip_img_path = root.join("lazy-shot.png");
    let clip_png = crate::clipboard::encode_png_rgba(4, 4, &[0x7Fu8; 64]).unwrap();
    fs::write(&clip_img_path, &clip_png).unwrap();
    core.record_system_clipboard_image(501, false, clip_png.clone(), None, None);
    let cb_effs = core.handle_ui_message(UiToHost::QueryChanged {
        query: "cb".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 0,
    });
    let cb_url = cb_effs
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ResultsUpdate {
                clipboard_items, ..
            }) => clipboard_items
                .iter()
                .find(|c| c.kind == "image")
                .and_then(|c| c.image_data_uri.clone()),
            _ => None,
        })
        .expect("clipboard image must have PREVIEW_ORIGIN URL");
    let reg_arc = core.preview_registry();
    {
        let reg = reg_arc.lock().unwrap();
        assert_eq!(
            reg.total_bytes(),
            0,
            "clipboard image registration must not eagerly fs::read PNG bytes into memory"
        );
    }
    let streamed = crate::webview::resolve_virtual_request_lazy(&cb_url, None, &reg_arc);
    assert_eq!(streamed.status, 200);
    assert_eq!(streamed.body, clip_png);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn clipboard_privacy_default_off_ephemeral_decoupling_migration_and_async_opt_in() {
    let root_path = std::env::temp_dir().join(format!(
        "lumen-win-clipboard-privacy-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    fs::create_dir_all(&root_path).unwrap();
    struct CleanDir(PathBuf);
    impl Drop for CleanDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let root = CleanDir(root_path);
    let shared_engine = EngineHandle::open(&root.0.join("shared-test.sqlite")).unwrap();
    // Helper to build a HostCore backed by `WinSettings::load(&dir/windows-settings.json)`.
    let build_core_from_dir = |dir: &Path| -> HostCore {
        fs::create_dir_all(dir).unwrap();
        let settings_path = dir.join("windows-settings.json");
        let settings = WinSettings::load(&settings_path).unwrap();
        HostCore::new(
            shared_engine.clone(),
            AppCatalog::default(),
            settings,
            settings_path,
            Box::new(SmokeMockDialog::default()),
            false,
            "en-US".to_string(),
        )
    };
    let sample_png = crate::clipboard::encode_png_rgba(4, 4, &[0xAAu8; 64]).unwrap();

    // (a) Fresh install: default off, zero clipboard-history.json / media created on text/image/file copy,
    //     restart stays empty, while 60s ephemeral quick-paste context (`fresh_text`) still works
    //     when `selection_enabled` is true and is gated off when `selection_enabled` is false.
    let fresh_dir = root.0.join("fresh");
    let fresh_history_path = fresh_dir.join("clipboard-history.json");
    let fresh_media_dir = fresh_dir.join("clipboard-media");
    {
        let mut core = build_core_from_dir(&fresh_dir);
        assert!(!core.settings().clipboard_enabled);
        assert!(core.settings().clipboard_default_migrated);
        assert!(!core.settings().clipboard_migration_pending);
        assert!(core.settings().selection_enabled);
        assert!(!fresh_history_path.exists());
        assert!(!core.clipboard_writer.has_spawned_worker());

        core.record_system_clipboard_change(
            10,
            false,
            Some("ephemeral quick paste".to_string()),
            Some("Notepad".to_string()),
        );
        // 60s ephemeral quick-paste context works even with persistent clipboard_enabled == false.
        assert_eq!(
            core.read_fresh_clipboard_text(|| Some("ephemeral quick paste".to_string()))
                .as_deref(),
            Some("ephemeral quick paste")
        );

        // Sensitive copy suppresses ephemeral quick-paste context as well.
        core.record_system_clipboard_change(
            11,
            true,
            Some("super-secret-password".to_string()),
            Some("1Password".to_string()),
        );
        assert_eq!(
            core.read_fresh_clipboard_text(|| Some("super-secret-password".to_string())),
            None
        );

        // Image and file copies do not record or persist when clipboard_enabled == false.
        core.record_system_clipboard_image(12, false, sample_png.clone(), None, None);
        core.record_system_clipboard_files(
            13,
            false,
            vec![r"C:\Users\alice\report.pdf".to_string()],
            Some("Explorer".to_string()),
        );
        core.record_system_clipboard_change(14, false, Some("still ephemeral".to_string()), None);
        assert_eq!(
            core.read_fresh_clipboard_text(|| Some("still ephemeral".to_string()))
                .as_deref(),
            Some("still ephemeral")
        );

        // Disabling selection_enabled gates off ephemeral fresh_text cleanly.
        let _ = core.handle_ui_message(UiToHost::SetSelectionEnabled { enabled: false });
        assert_eq!(
            core.read_fresh_clipboard_text(|| Some("still ephemeral".to_string())),
            None
        );

        assert!(core.clipboard.items.is_empty());
        core.flush_clipboard_persistence().unwrap();
        assert!(!core.clipboard_writer.has_spawned_worker());
        assert!(!fresh_history_path.exists());
        assert!(!fresh_media_dir.exists());
    }
    // Restart from fresh_dir stays completely empty and still has no clipboard-history.json.
    {
        let restarted = build_core_from_dir(&fresh_dir);
        assert!(!restarted.settings().clipboard_enabled);
        assert!(!restarted.settings().clipboard_migration_pending);
        assert!(restarted.clipboard.items.is_empty());
        assert!(!fresh_history_path.exists());
    }

    // (b) Legacy settings.json missing clipboard_enabled & clipboard_default_migrated -> default off, no banner.
    let legacy_missing_dir = root.0.join("legacy-missing");
    fs::create_dir_all(&legacy_missing_dir).unwrap();
    fs::write(
        legacy_missing_dir.join("windows-settings.json"),
        r#"{"theme_mode":"dark"}"#,
    )
    .unwrap();
    {
        let core = build_core_from_dir(&legacy_missing_dir);
        assert!(!core.settings().clipboard_enabled);
        assert!(core.settings().clipboard_default_migrated);
        assert!(!core.settings().clipboard_migration_pending);
        assert!(!core.settings_snapshot().clipboard_migration_pending);
        assert!(matches!(
            core.state_update_message(),
            HostToUi::StateUpdate {
                clipboard_migration_pending: false,
                ..
            }
        ));
    }

    // (c) v0.11.0 upgrade ("clipboard_enabled": true, missing clipboard_default_migrated):
    //     sets clipboard_migration_pending=true, pauses new writes, preserves existing history,
    //     and tests all resolution paths (keep_enabled, keep_off+clear, dismiss, settings toggle).
    let seed_v011_upgrade_dir = |name: &str| -> PathBuf {
        let dir = root.0.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("windows-settings.json"),
            r#"{"clipboard_enabled":true,"clipboard_limit":150}"#,
        )
        .unwrap();
        let mut seeded = ClipboardHistoryStore::load(dir.join("clipboard-history.json"), 150)
            .expect("seed history");
        seeded.record_text_with_source("legacy preserved clip", 1_700_000_000, Some("Code".into()));
        seeded.save().expect("save seeded history");
        dir
    };

    // (c1) Keep Enabled (`keep_enabled: true, clear_history: false`)
    {
        let dir = seed_v011_upgrade_dir("upgrade-keep");
        let history_path = dir.join("clipboard-history.json");
        let mut core = build_core_from_dir(&dir);
        assert!(!core.settings().clipboard_enabled);
        assert!(core.settings().clipboard_migration_pending);
        assert!(core.settings_snapshot().clipboard_migration_pending);
        assert!(matches!(
            core.state_update_message(),
            HostToUi::StateUpdate {
                clipboard_migration_pending: true,
                ..
            }
        ));
        let (_, h_with_banner) = core.current_logical_size();
        assert_eq!(core.clipboard.items.len(), 1);
        assert_eq!(
            core.clipboard.items[0].text.as_deref(),
            Some("legacy preserved clip")
        );

        // New copies are blocked while migration is pending.
        core.record_system_clipboard_change(20, false, Some("blocked while pending".into()), None);
        assert_eq!(core.clipboard.items.len(), 1);

        let eff = core.handle_ui_message(UiToHost::ResolveClipboardMigration {
            keep_enabled: true,
            clear_history: false,
        });
        assert!(eff.iter().any(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                if s.clipboard_enabled && !s.clipboard_migration_pending
        )));
        assert!(eff.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::StateUpdate {
                clipboard_migration_pending: false,
                ..
            })
        )));
        let (_, h_without_banner) = core.current_logical_size();
        assert!(h_with_banner > h_without_banner);

        // New copy now persists asynchronously after explicit keep-enabled resolution.
        core.record_system_clipboard_change(21, false, Some("post opt-in clip".into()), None);
        core.flush_clipboard_persistence().unwrap();
        let reloaded_hist = ClipboardHistoryStore::load(&history_path, 150).unwrap();
        assert_eq!(reloaded_hist.items.len(), 2);
        assert_eq!(
            reloaded_hist.items[0].text.as_deref(),
            Some("post opt-in clip")
        );
        assert_eq!(
            reloaded_hist.items[1].text.as_deref(),
            Some("legacy preserved clip")
        );

        // Reloading settings keeps enabled=true without re-triggering banner.
        let reloaded_settings = WinSettings::load(&dir.join("windows-settings.json")).unwrap();
        assert!(reloaded_settings.clipboard_enabled);
        assert!(reloaded_settings.clipboard_default_migrated);
        assert!(!reloaded_settings.clipboard_migration_pending);
    }

    // (c2) Keep Off & Clear (`keep_enabled: false, clear_history: true`)
    {
        let dir = seed_v011_upgrade_dir("upgrade-clear");
        let history_path = dir.join("clipboard-history.json");
        let mut core = build_core_from_dir(&dir);
        assert!(core.settings().clipboard_migration_pending);
        assert_eq!(core.clipboard.items.len(), 1);

        let _ = core.handle_ui_message(UiToHost::ResolveClipboardMigration {
            keep_enabled: false,
            clear_history: true,
        });
        assert!(!core.settings().clipboard_enabled);
        assert!(!core.settings().clipboard_migration_pending);
        assert!(core.clipboard.items.is_empty());

        let reloaded_hist = ClipboardHistoryStore::load(&history_path, 150).unwrap();
        assert!(reloaded_hist.items.is_empty());
        let raw_hist = fs::read_to_string(&history_path).unwrap();
        assert!(!raw_hist.contains("legacy preserved clip"));
    }

    // (c3) Keep Off & Preserve History / Dismiss (`keep_enabled: false, clear_history: false`)
    {
        let dir = seed_v011_upgrade_dir("upgrade-dismiss");
        let history_path = dir.join("clipboard-history.json");
        let mut core = build_core_from_dir(&dir);
        assert!(core.settings().clipboard_migration_pending);

        let _ = core.handle_ui_message(UiToHost::ResolveClipboardMigration {
            keep_enabled: false,
            clear_history: false,
        });
        assert!(!core.settings().clipboard_enabled);
        assert!(!core.settings().clipboard_migration_pending);
        assert_eq!(core.clipboard.items.len(), 1);
        let reloaded_hist = ClipboardHistoryStore::load(&history_path, 150).unwrap();
        assert_eq!(reloaded_hist.items.len(), 1);
        assert_eq!(
            reloaded_hist.items[0].text.as_deref(),
            Some("legacy preserved clip")
        );
    }

    // (c4) Explicitly toggling clipboard_enabled in Settings clears clipboard_migration_pending.
    {
        let dir = seed_v011_upgrade_dir("upgrade-settings-toggle");
        let mut core = build_core_from_dir(&dir);
        assert!(core.settings().clipboard_migration_pending);

        let _ = core.handle_ui_message(UiToHost::SetClipboardConfig {
            enabled: true,
            limit: 150,
        });
        assert!(core.settings().clipboard_enabled);
        assert!(!core.settings().clipboard_migration_pending);
    }

    // (d) Portable directory mode: `<exe_dir>/portable.flag` resolves `<exe_dir>/data`.
    {
        let portable_exe = root.0.join("portable-exe");
        fs::create_dir_all(&portable_exe).unwrap();
        fs::write(portable_exe.join("portable.flag"), b"").unwrap();
        let portable_data = crate::paths::resolve_data_dir_for(Some(&portable_exe));
        assert_eq!(portable_data, portable_exe.join("data"));
        let mut core = build_core_from_dir(&portable_data);
        assert!(!core.settings().clipboard_enabled);
        assert!(!core.settings().clipboard_migration_pending);
        core.record_system_clipboard_change(30, false, Some("portable ephemeral".into()), None);
        assert!(!portable_data.join("clipboard-history.json").exists());
        assert_eq!(
            core.read_fresh_clipboard_text(|| Some("portable ephemeral".into()))
                .as_deref(),
            Some("portable ephemeral")
        );
    }

    // (e) Explicit opt-in persists asynchronously (after flush), skips sensitive markers, and clears cleanly.
    {
        let opt_in_dir = root.0.join("opt-in");
        let history_path = opt_in_dir.join("clipboard-history.json");
        let mut core = build_core_from_dir(&opt_in_dir);
        let _ = core.handle_ui_message(UiToHost::SetClipboardConfig {
            enabled: true,
            limit: 50,
        });
        core.record_system_clipboard_change(
            40,
            false,
            Some("normal text".into()),
            Some("Code".into()),
        );
        core.record_system_clipboard_change(
            41,
            true,
            Some("secret-password".into()),
            Some("KeePass".into()),
        );
        core.record_system_clipboard_image(42, true, sample_png.clone(), None, None);
        core.record_system_clipboard_files(43, true, vec![r"C:\secret\keys.pem".into()], None);
        core.record_system_clipboard_image(
            44,
            false,
            sample_png.clone(),
            None,
            Some("SnippingTool".into()),
        );
        core.record_system_clipboard_files(
            45,
            false,
            vec![r"C:\docs\notes.md".into()],
            Some("Explorer".into()),
        );

        core.flush_clipboard_persistence().unwrap();
        let persisted = ClipboardHistoryStore::load(&history_path, 50).unwrap();
        assert_eq!(persisted.items.len(), 3);
        let raw = fs::read_to_string(&history_path).unwrap();
        assert!(raw.contains("normal text"));
        assert!(raw.contains("notes.md"));
        assert!(!raw.contains("secret-password"));
        assert!(!raw.contains("keys.pem"));

        let media_path = persisted
            .items
            .iter()
            .find(|i| i.kind == "image")
            .and_then(|i| i.file_path.as_deref())
            .map(PathBuf::from)
            .expect("image media path");
        assert!(media_path.is_file());

        let _ = core.handle_ui_message(UiToHost::ClipboardAction {
            action: "clear_all".to_string(),
            id: None,
        });
        assert!(core.clipboard.items.is_empty());
        assert!(!media_path.exists());
        let cleared = ClipboardHistoryStore::load(&history_path, 50).unwrap();
        assert!(cleared.items.is_empty());
    }
}

#[test]
fn app_context_action_and_activate_share_hashed_frecency_key_without_plaintext_leak() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);

    let lnk_file = temp.0.join("PrivateTool.lnk");
    fs::write(&lnk_file, b"synthetic shortcut").unwrap();
    let app_path = lnk_file.to_string_lossy().into_owned();
    let app_id = format!("app:lnk:{app_path}");
    let app_row = ResultRow {
        id: app_id.clone(),
        title: "PrivateTool".to_string(),
        subtitle: app_path.clone(),
        path: Some(app_path.clone()),
        kind: ResultKind::App,
        availability: Some("local".to_string()),
        category_badge: Some("App".to_string()),
        icon_data_uri: None,
        symbol: Some("app".to_string()),
        snippet: None,
        pdf_page: None,
        has_preview: false,
        highlight_ranges: Vec::new(),
        mtime: None,
        size_bytes: None,
    };
    core.results = vec![app_row.clone()];
    core.selected_index = 0;

    // Context-menu launch_app receives row.path, but must record under frecency_key_for_row(&app_row) (row.id).
    let _ = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "launch_app".to_string(),
        path: app_path.clone(),
    });
    assert_eq!(core.frecency.len(), 1);
    let now = current_unix_ms() + 1_000;
    let score_after_context = core.frecency.decayed_score(&app_id, now);
    assert!(
        score_after_context > 0.0,
        "launch_app context action must record under app row.id key"
    );
    assert_eq!(
        core.frecency.decayed_score(&app_path, now),
        0.0,
        "launch_app must not split frecency into a separate file-path key"
    );

    // Reopen results and directly activate the same row: must increment the exact same hashed key.
    core.results = vec![app_row];
    core.selected_index = 0;
    let activate_effs = core.handle_ui_message(UiToHost::Activate {
        index: 0,
        alternate: false,
        expected_id: None,
        results_gen: None,
    });
    assert!(
        !activate_effs.is_empty(),
        "direct app activation must succeed"
    );
    assert_eq!(core.frecency.len(), 1);
    let score_after_activate = core.frecency.decayed_score(&app_id, now + 1_000);
    assert!(score_after_activate > score_after_context);

    // Persisted frecency.json contains zero plaintext paths/app IDs and only hashed id:<64hex>.
    let raw_json = fs::read_to_string(temp.0.join("frecency.json")).expect("read frecency.json");
    let lower = raw_json.to_lowercase();
    assert!(!lower.contains("privatetool"));
    assert!(!lower.contains("app:lnk:"));
    assert!(raw_json.contains(&crate::frecency::hash_key(&app_id)));
}

#[test]
fn stale_query_changed_with_older_query_gen_is_ignored_and_newer_bumps_results_gen() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);

    let eff5 = core.handle_ui_message(UiToHost::QueryChanged {
        query: "qingsong".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 5,
    });
    let (gen5, res_gen5, force5) = eff5
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ResultsUpdate {
                query,
                query_gen,
                results_gen,
                force_query_sync,
                ..
            }) if query == "qingsong" => Some((*query_gen, *results_gen, *force_query_sync)),
            _ => None,
        })
        .expect("ResultsUpdate emitted for query_gen 5");
    assert_eq!(gen5, 5);
    assert!(res_gen5 >= 1);
    assert!(!force5);

    // Out-of-order older query_gen must be ignored completely.
    let stale_eff = core.handle_ui_message(UiToHost::QueryChanged {
        query: "qing".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 4,
    });
    assert!(
        stale_eff.is_empty(),
        "stale QueryChanged with older query_gen must return empty effects"
    );
    assert_eq!(core.query, "qingsong");
    assert_eq!(core.client_query_gen, 5);
    assert_eq!(core.results_gen, res_gen5);

    // Newer query_gen advances both client_query_gen and results_gen.
    let eff6 = core.handle_ui_message(UiToHost::QueryChanged {
        query: "qingsong2".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 6,
    });
    let (gen6, res_gen6, force6) = eff6
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ResultsUpdate {
                query,
                query_gen,
                results_gen,
                force_query_sync,
                ..
            }) if query == "qingsong2" => Some((*query_gen, *results_gen, *force_query_sync)),
            _ => None,
        })
        .expect("ResultsUpdate emitted for query_gen 6");
    assert_eq!(gen6, 6);
    assert!(res_gen6 > res_gen5);
    assert!(!force6);

    // UiToHost::Ready resets client_query_gen so a fresh WebView starting at query_gen 1 works.
    let _ = core.handle_ui_message(UiToHost::Ready);
    assert_eq!(core.client_query_gen, 0);
    let eff_reloaded = core.handle_ui_message(UiToHost::QueryChanged {
        query: "after-reload".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 1,
    });
    assert!(!eff_reloaded.is_empty());
    assert_eq!(core.query, "after-reload");
    assert_eq!(core.client_query_gen, 1);
}

#[test]
fn activate_relocates_by_expected_id_and_noops_when_missing_or_stale_results_gen() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);

    let file_a = temp.0.join("alpha.txt");
    let file_b = temp.0.join("beta.txt");
    let file_c = temp.0.join("gamma.txt");
    fs::write(&file_a, b"alpha").unwrap();
    fs::write(&file_b, b"beta").unwrap();
    fs::write(&file_c, b"gamma").unwrap();

    let make_row = |id: &str, p: &Path| ResultRow {
        id: id.to_string(),
        title: p.file_name().unwrap().to_string_lossy().into_owned(),
        subtitle: p.display().to_string(),
        path: Some(p.display().to_string()),
        kind: ResultKind::File,
        availability: Some("local".to_string()),
        category_badge: Some("File".to_string()),
        icon_data_uri: None,
        symbol: Some("file".to_string()),
        snippet: None,
        pdf_page: None,
        has_preview: true,
        highlight_ranges: Vec::new(),
        mtime: None,
        size_bytes: None,
    };
    let row_a = make_row("file:a", &file_a);
    let row_b = make_row("file:b", &file_b);
    let row_c = make_row("file:c", &file_c);

    // Initial order: [a, b] -> UI saw row_b at index 1 under gen1.
    core.results = vec![row_a.clone(), row_b.clone()];
    let gen1 = core.bump_results_gen();

    // Lane 2 inserts row_c at top, shifting row_b from index 1 -> index 2!
    core.results = vec![row_c.clone(), row_a.clone(), row_b.clone()];
    let gen2 = core.bump_results_gen();

    let eff = core.handle_ui_message(UiToHost::Activate {
        index: 1,
        alternate: false,
        expected_id: Some("file:b".to_string()),
        results_gen: Some(gen1),
    });
    let activated_path = eff
        .iter()
        .find_map(|e| match e {
            HostEffect::PerformShellAction { path, .. } => Some(path.clone()),
            _ => None,
        })
        .expect("Activate must relocate and launch row_b");
    assert_eq!(
        activated_path,
        file_b.display().to_string(),
        "must activate relocated row_b, NOT row_a that shifted into index 1"
    );

    // When expected_id is no longer in self.results, Activate safely no-ops instead of launching row_c.
    core.results = vec![row_c.clone()];
    let gen3 = core.bump_results_gen();
    let missing_eff = core.handle_ui_message(UiToHost::Activate {
        index: 0,
        alternate: false,
        expected_id: Some("file:b".to_string()),
        results_gen: Some(gen2),
    });
    assert!(
        missing_eff.is_empty(),
        "Activate with missing expected_id must no-op to prevent wrong-file launch"
    );

    // When expected_id is None and results_gen is stale, Activate safely no-ops.
    let stale_gen_eff = core.handle_ui_message(UiToHost::Activate {
        index: 0,
        alternate: false,
        expected_id: None,
        results_gen: Some(gen2),
    });
    assert!(
        stale_gen_eff.is_empty(),
        "Activate with mismatched results_gen must no-op"
    );

    // Matching results_gen without expected_id still succeeds.
    let matching_gen_eff = core.handle_ui_message(UiToHost::Activate {
        index: 0,
        alternate: false,
        expected_id: None,
        results_gen: Some(gen3),
    });
    assert!(matching_gen_eff.iter().any(|e| matches!(
        e,
        HostEffect::PerformShellAction { path, .. } if path == &file_c.display().to_string()
    )));
}

#[test]
fn context_menu_and_file_drag_enforce_expected_id_and_results_gen() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);

    let file1 = temp.0.join("first.txt");
    let file2 = temp.0.join("second.txt");
    fs::write(&file1, b"first").unwrap();
    fs::write(&file2, b"second").unwrap();

    let make_row = |id: &str, p: &Path| ResultRow {
        id: id.to_string(),
        title: p.file_name().unwrap().to_string_lossy().into_owned(),
        subtitle: p.display().to_string(),
        path: Some(p.display().to_string()),
        kind: ResultKind::File,
        availability: Some("local".to_string()),
        category_badge: Some("File".to_string()),
        icon_data_uri: None,
        symbol: Some("file".to_string()),
        snippet: None,
        pdf_page: None,
        has_preview: true,
        highlight_ranges: Vec::new(),
        mtime: None,
        size_bytes: None,
    };
    let row1 = make_row("file:first", &file1);
    let row2 = make_row("file:second", &file2);

    core.results = vec![row1.clone(), row2.clone()];
    let gen1 = core.bump_results_gen();

    // Swap order: row1 moves from index 0 -> index 1.
    core.results = vec![row2.clone(), row1.clone()];
    let gen2 = core.bump_results_gen();

    // OpenContextMenuAt relocates row1 to index 1 and updates selected_index.
    let ctx_eff = core.handle_ui_message(UiToHost::OpenContextMenuAt {
        index: 0,
        expected_id: Some("file:first".to_string()),
        results_gen: Some(gen1),
    });
    assert_eq!(core.selected_index, 1);
    assert!(ctx_eff.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, .. })
    )));

    // Missing expected_id or stale results_gen no-ops for OpenContextMenuAt.
    assert!(
        core.handle_ui_message(UiToHost::OpenContextMenuAt {
            index: 0,
            expected_id: Some("file:gone".to_string()),
            results_gen: Some(gen2),
        })
        .is_empty()
    );
    assert!(
        core.handle_ui_message(UiToHost::OpenContextMenuAt {
            index: 0,
            expected_id: None,
            results_gen: Some(gen1),
        })
        .is_empty()
    );

    // StartFileDrag relocates row1 to index 1 and drags file1 (NOT file2 at index 0).
    let drag_eff = core.handle_ui_message(UiToHost::StartFileDrag {
        index: 0,
        expected_id: Some("file:first".to_string()),
        results_gen: Some(gen1),
        paths: Vec::new(),
    });
    let dragged_path = drag_eff
        .iter()
        .find_map(|e| match e {
            HostEffect::StartFileDrag { path } => Some(path.clone()),
            _ => None,
        })
        .expect("StartFileDrag must relocate and drag file1");
    assert_eq!(
        dragged_path.file_name().and_then(|s| s.to_str()),
        Some("first.txt")
    );

    // Missing expected_id or stale results_gen no-ops for StartFileDrag.
    assert!(
        core.handle_ui_message(UiToHost::StartFileDrag {
            index: 0,
            expected_id: Some("file:gone".to_string()),
            results_gen: Some(gen2),
            paths: Vec::new(),
        })
        .is_empty()
    );
    assert!(
        core.handle_ui_message(UiToHost::StartFileDrag {
            index: 0,
            expected_id: None,
            results_gen: Some(gen1),
            paths: Vec::new(),
        })
        .is_empty()
    );
}

#[test]
fn force_query_sync_true_only_on_host_driven_resets_and_never_on_ambient_updates() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);

    // 1. Ambient state_update_message emits force_query_sync: false.
    let HostToUi::StateUpdate {
        force_query_sync, ..
    } = core.state_update_message()
    else {
        panic!("expected StateUpdate");
    };
    assert!(!force_query_sync);

    // 2. prepare_for_instant_show emits force_query_sync: true once, then resets to false.
    let (show_gen, show_effs) = core.prepare_for_instant_show(42, None);
    assert!(show_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::StateUpdate {
            force_query_sync: true,
            ..
        })
    )));
    assert!(matches!(
        core.state_update_message(),
        HostToUi::StateUpdate {
            force_query_sync: false,
            ..
        }
    ));

    // 3. apply_async_show_probe is ambient and must emit force_query_sync: false.
    let probe_effs = core.apply_async_show_probe(
        show_gen,
        Some(CapturedContext::SelectedText {
            text: "hello".to_string(),
            app_name: Some("Notepad".to_string()),
            can_replace: false,
        }),
        None,
        Vec::new(),
        None,
    );
    assert!(probe_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::StateUpdate {
            force_query_sync: false,
            ..
        })
    )));

    // 4. PushFolderScope & PopFolderScope emit force_query_sync: true and do not stick.
    let push_effs = core.handle_ui_message(UiToHost::PushFolderScope {
        path: temp.0.display().to_string(),
        name: "Temp".to_string(),
    });
    assert!(push_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::StateUpdate {
            force_query_sync: true,
            ..
        })
    )));
    assert!(matches!(
        core.state_update_message(),
        HostToUi::StateUpdate {
            force_query_sync: false,
            ..
        }
    ));

    let pop_effs = core.handle_ui_message(UiToHost::PopFolderScope);
    assert!(pop_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::StateUpdate {
            force_query_sync: true,
            ..
        })
    )));
    assert!(matches!(
        core.state_update_message(),
        HostToUi::StateUpdate {
            force_query_sync: false,
            ..
        }
    ));

    // 5. ClosePanel emits force_query_sync: true BEFORE HidePanel so it never wakes a hidden WebView2.
    let close_effs = core.handle_ui_message(UiToHost::ClosePanel);
    let sync_pos = close_effs
        .iter()
        .position(|e| {
            matches!(
                e,
                HostEffect::SendToUi(HostToUi::StateUpdate {
                    force_query_sync: true,
                    ..
                })
            )
        })
        .expect("ClosePanel must emit StateUpdate with force_query_sync: true");
    let hide_pos = close_effs
        .iter()
        .position(|e| matches!(e, HostEffect::HidePanel))
        .expect("ClosePanel must emit HidePanel");
    assert!(
        sync_pos < hide_pos,
        "StateUpdate must be sent before HidePanel hides WebView2"
    );
    assert!(matches!(
        core.state_update_message(),
        HostToUi::StateUpdate {
            force_query_sync: false,
            ..
        }
    ));

    // 6. Direct dismiss_transient_state followed by state_update_message consumes one-shot true.
    core.dismiss_transient_state();
    assert!(matches!(
        core.state_update_message(),
        HostToUi::StateUpdate {
            force_query_sync: true,
            ..
        }
    ));
    assert!(matches!(
        core.state_update_message(),
        HostToUi::StateUpdate {
            force_query_sync: false,
            ..
        }
    ));

    // 7. fill_query_from_host emits StateUpdate with force_query_sync: true.
    let fill_effs = core.fill_query_from_host("tr ".to_string());
    assert!(fill_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::StateUpdate {
            query,
            force_query_sync: true,
            ..
        }) if query == "tr "
    )));
    assert!(matches!(
        core.state_update_message(),
        HostToUi::StateUpdate {
            force_query_sync: false,
            ..
        }
    ));
}

#[test]
fn instant_show_defers_cold_recent_files_and_gates_async_hydration() {
    let root = std::env::temp_dir().join(format!(
        "lumen-win-instant-show-recent-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    let mut core = make_host_core(&root);
    core.settings_mut().show_recent_files = true;

    // Cold engine: prepare_for_instant_show must not block on SQLite and must flag hydration.
    let (gen1, _) = core.prepare_for_instant_show(0x1111, None);
    assert!(
        core.recent_files_pending_in_show(),
        "cold prepare_for_instant_show should defer recent files to PassiveShow"
    );
    assert!(
        !core.results.iter().any(|r| r.id.starts_with("recent:")),
        "cold prepare_for_instant_show should not synchronously populate recent rows"
    );

    let sample_hit = lumen::Hit {
        path: root.join("alpha.txt").to_string_lossy().into_owned(),
        name: "alpha.txt".to_string(),
        kind: "file".to_string(),
        availability: "local".to_string(),
        matched_by: "recent".to_string(),
        snippet: None,
        document_stamp: None,
        pdf_page: None,
        score: None,
        mtime: None,
        size_bytes: None,
    };

    // Matching generation with empty query hydrates recent rows and clears the pending flag.
    let effs =
        core.apply_async_show_probe(gen1, None, None, Vec::new(), Some(vec![sample_hit.clone()]));
    assert!(
        effs.iter()
            .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::StateUpdate { .. })))
    );
    assert!(!core.recent_files_pending_in_show());
    assert!(
        core.results
            .iter()
            .any(|r| r.id == format!("recent:{}", sample_hit.path)),
        "matching async show probe should hydrate recent files when query is empty"
    );

    // Next show: stale generation must be dropped.
    let (gen2, _) = core.prepare_for_instant_show(0x2222, None);
    let stale =
        core.apply_async_show_probe(gen1, None, None, Vec::new(), Some(vec![sample_hit.clone()]));
    assert!(
        stale.is_empty(),
        "stale generation recent_files must be dropped"
    );

    // If the user has already started typing, late async recent_files must not disturb results.
    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: "hello".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 1,
    });
    let late_while_typing =
        core.apply_async_show_probe(gen2, None, None, Vec::new(), Some(vec![sample_hit]));
    assert!(
        late_while_typing.is_empty(),
        "late recent_files must be ignored once the user starts typing"
    );
    assert!(!core.results.iter().any(|r| r.id.starts_with("recent:")));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn instant_show_skips_duplicate_resize_and_async_search_shares_cow_arcs() {
    let root = std::env::temp_dir().join(format!("lumen-win-cow-wake-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let doc = root.join("report-alpha.txt");
    std::fs::write(&doc, b"alpha body").unwrap();

    let mut core = make_host_core(&root);

    // 1. prepare_for_instant_show must NOT emit HostEffect::ResizePanel (show_panel already calls
    //    reposition_and_resize_main() right before execute_effects()).
    let ctx = CapturedContext::SelectedText {
        text: "selected snippet".to_string(),
        app_name: Some("Notepad".to_string()),
        can_replace: false,
    };
    let (_gen, show_effs) = core.prepare_for_instant_show(0x4242, Some(ctx));
    assert!(
        !show_effs
            .iter()
            .any(|e| matches!(e, HostEffect::ResizePanel)),
        "prepare_for_instant_show must not emit duplicate ResizePanel"
    );

    // 2. Consecutive keystrokes share settings, frecency, and captured_context via O(1) Arc::clone.
    let effs1 = core.handle_ui_message(UiToHost::QueryChanged {
        query: "rep".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 1,
    });
    let effs2 = core.handle_ui_message(UiToHost::QueryChanged {
        query: "repo".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 2,
    });
    let extract = |effs: &[HostEffect]| {
        effs.iter()
            .find_map(|e| match e {
                HostEffect::ScheduleAsyncSearch {
                    settings,
                    frecency,
                    captured_context,
                    ..
                } => Some((
                    Arc::clone(settings),
                    Arc::clone(frecency),
                    captured_context.as_ref().map(Arc::clone),
                )),
                _ => None,
            })
            .expect("expected ScheduleAsyncSearch")
    };
    let (s1, f1, c1) = extract(&effs1);
    let (s2, f2, c2) = extract(&effs2);
    assert!(Arc::ptr_eq(&s1, &s2));
    assert!(Arc::ptr_eq(&s1, &core.settings));
    assert!(Arc::ptr_eq(&f1, &f2));
    assert!(Arc::ptr_eq(&f1, &core.frecency));
    assert!(Arc::ptr_eq(c1.as_ref().unwrap(), c2.as_ref().unwrap()));

    // 3. Copy-on-write detaches settings and frecency only on mutation.
    let _ = core.handle_ui_message(UiToHost::SetShowRecentFiles {
        enabled: !core.settings().show_recent_files,
    });
    core.record_frecency_key(&doc.display().to_string());
    let effs3 = core.handle_ui_message(UiToHost::QueryChanged {
        query: "repor".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 3,
    });
    let (s3, f3, c3) = extract(&effs3);
    assert!(!Arc::ptr_eq(&s1, &s3));
    assert!(Arc::ptr_eq(&s3, &core.settings));
    assert!(!Arc::ptr_eq(&f1, &f3));
    assert!(Arc::ptr_eq(&f3, &core.frecency));
    // Unmutated captured_context stays shared.
    assert!(Arc::ptr_eq(c1.as_ref().unwrap(), c3.as_ref().unwrap()));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn custom_panel_keybindings_rebind_swap_global_conflict_and_dynamic_menus() {
    let temp = create_smoke_temp_dir().unwrap();
    let root = temp.0.as_path();
    let doc = root.join("plan.txt");
    std::fs::write(&doc, "keybindings").unwrap();
    let mut core = make_host_core(root);

    // 1. Panel keybinding recording pauses global hotkey via dedicated effect (never WinTap hook).
    let rec = core.handle_ui_message(UiToHost::SetPanelKeybindingRecording { active: true });
    assert!(
        rec.iter()
            .any(|e| matches!(e, HostEffect::SetPanelKeybindingRecording(true)))
    );
    assert!(
        !rec.iter()
            .any(|e| matches!(e, HostEffect::SetHotKeyRecording(_)))
    );

    // 2. Rebinding toggle_inline_preview to Ctrl+P persists and updates SettingsSnapshot & StateUpdate.
    let effs = core.handle_ui_message(UiToHost::SetKeybinding {
        action_id: "panel.toggle_inline_preview".to_string(),
        chord: Some("Ctrl+P".to_string()),
        conflict_mode: None,
    });
    assert!(effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::StateUpdate { keybindings, .. })
            if keybindings.iter().any(|k| k.action_id == "panel.toggle_inline_preview" && k.current_label.as_deref() == Some("Ctrl+P") && k.is_customized)
    )));
    let persisted = WinSettings::load(&root.join("settings.json")).unwrap();
    assert_eq!(
        persisted.keybindings.get("panel.toggle_inline_preview"),
        Some(&Some("Ctrl+P".to_string()))
    );

    // 3. Duplicate chord surfaces pending conflict, then swap exchanges copy_path and copy_name.
    let conflict_effs = core.handle_ui_message(UiToHost::SetKeybinding {
        action_id: "panel.copy_path".to_string(),
        chord: Some("Ctrl+Shift+C".to_string()),
        conflict_mode: Some("reject".to_string()),
    });
    assert!(conflict_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(snap))
            if snap.keybinding_conflict.as_ref().is_some_and(|c| c.existing_action_id == "panel.copy_name" && c.can_swap)
    )));
    let _ = core.handle_ui_message(UiToHost::SetKeybinding {
        action_id: "panel.copy_path".to_string(),
        chord: Some("Ctrl+Shift+C".to_string()),
        conflict_mode: Some("swap".to_string()),
    });

    // Context menu dynamically reflects swapped copy_name / copy_path shortcuts.
    core.results = vec![ResultRow {
        id: doc.display().to_string(),
        title: "plan.txt".to_string(),
        subtitle: root.display().to_string(),
        path: Some(doc.display().to_string()),
        kind: ResultKind::File,
        category_badge: Some("File".to_string()),
        availability: Some("local".to_string()),
        icon_data_uri: None,
        symbol: Some("file".to_string()),
        snippet: None,
        pdf_page: None,
        has_preview: true,
        highlight_ranges: Vec::new(),
        mtime: None,
        size_bytes: None,
    }];
    let menu = core.handle_ui_message(UiToHost::OpenContextMenuAt {
        index: 0,
        expected_id: None,
        results_gen: None,
    });
    assert!(menu.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items })
            if items.iter().any(|i| i.id == "copy_path" && i.shortcut.as_deref() == Some("Ctrl+Shift+C"))
            && items.iter().any(|i| i.id == "copy_name" && i.shortcut.as_deref() == Some("Ctrl+Alt+C"))
    )));

    // 4. Rejects binding global hotkey to an active panel shortcut (Ctrl+P).
    let global_conflict = core.handle_ui_message(UiToHost::SetHotKey {
        modifiers: crate::hotkey::MOD_CONTROL,
        vk: b'P' as u32,
        double_tap: None,
    });
    assert!(global_conflict.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
    )));
    assert!(
        !global_conflict
            .iter()
            .any(|e| matches!(e, HostEffect::RebindHotKey(_)))
    );

    // 5. `?` discovery shortcut legend reflects customized Ctrl+P and activating hint:shortcuts opens general-keybindings.
    let disc = core.handle_ui_message(UiToHost::QueryChanged {
        query: "?".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 1,
    });
    assert!(disc.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::ResultsUpdate { results, .. })
            if results.iter().any(|r| r.id == "hint:shortcuts" && r.subtitle.contains("Space / Ctrl+P"))
    )));
    let hint_idx = core
        .results
        .iter()
        .position(|r| r.id == "hint:shortcuts")
        .expect("hint:shortcuts row");
    let jump = core.handle_ui_message(UiToHost::Activate {
        index: hint_idx,
        alternate: false,
        expected_id: Some("hint:shortcuts".to_string()),
        results_gen: None,
    });
    assert!(jump.iter().any(|e| matches!(
        e,
        HostEffect::OpenSettingsWindow(Some(tab)) if tab == "general-keybindings"
    )));

    // 6. Reset all restores defaults cleanly.
    let _ = core.handle_ui_message(UiToHost::ResetAllKeybindings);
    assert!(core.settings().keybindings.is_empty());
}

#[test]
fn move_selection_wraps_single_steps_and_clamps_page_steps() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);
    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: "?".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 1,
    });
    let total = core.results.len();
    assert!(total >= 3, "expected at least 3 discovery rows");
    assert_eq!(core.selected_index, 0);

    // Up from top wraps directly to the bottom row, then moves upward cleanly.
    let _ = core.handle_ui_message(UiToHost::MoveSelection { delta: -1 });
    assert_eq!(core.selected_index, total - 1);
    let _ = core.handle_ui_message(UiToHost::MoveSelection { delta: -1 });
    assert_eq!(core.selected_index, total - 2);

    // Down past the bottom row wraps cleanly back to row 0.
    let _ = core.handle_ui_message(UiToHost::MoveSelection { delta: 1 });
    assert_eq!(core.selected_index, total - 1);
    let _ = core.handle_ui_message(UiToHost::MoveSelection { delta: 1 });
    assert_eq!(core.selected_index, 0);

    // Page/Home/End jumps stay clamped at list boundaries rather than wrapping.
    let _ = core.handle_ui_message(UiToHost::MoveSelection { delta: 1_000_000 });
    assert_eq!(core.selected_index, total - 1);
    let _ = core.handle_ui_message(UiToHost::MoveSelection { delta: -1_000_000 });
    assert_eq!(core.selected_index, 0);
}

#[test]
fn user_flow_copy_text_lane2_rerank_pinning_and_settings_snapshot_completeness() {
    let temp = create_smoke_temp_dir().unwrap();
    let root = temp.0.as_path();
    let file_a = root.join("plan-a.txt");
    let file_b = root.join("plan-b.txt");
    let file_c = root.join("plan-c.txt");
    fs::write(&file_a, "alpha").unwrap();
    fs::write(&file_b, "beta").unwrap();
    fs::write(&file_c, "gamma").unwrap();

    let mut core = make_host_core(root);

    // 1. CopyText IPC (used by Settings "Copy Error") emits HostEffect::CopyText with localized toast,
    //    and empty payload is a safe no-op.
    assert!(
        core.handle_ui_message(UiToHost::CopyText {
            text: String::new(),
        })
        .is_empty()
    );
    let copy_effs = core.handle_ui_message(UiToHost::CopyText {
        text: "WinHttpSendRequest failed: 0x80072EFD".to_string(),
    });
    assert!(copy_effs.iter().any(|e| matches!(
        e,
        HostEffect::CopyText { text, toast_message: Some(_) }
            if text == "WinHttpSendRequest failed: 0x80072EFD"
    )));

    // 2. Lane-2 async re-ranking keeps user-navigated selection pinned to the same row ID
    //    and enforces expected_id consistency on Enter activation.
    let row = |id: &str, title: &str, p: &Path| ResultRow {
        id: id.to_string(),
        title: title.to_string(),
        subtitle: root.display().to_string(),
        path: Some(p.display().to_string()),
        kind: ResultKind::File,
        category_badge: Some("File".to_string()),
        availability: Some("local".to_string()),
        icon_data_uri: None,
        symbol: Some("file".to_string()),
        snippet: None,
        pdf_page: None,
        has_preview: true,
        highlight_ranges: Vec::new(),
        mtime: None,
        size_bytes: None,
    };
    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: "plan".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 1,
    });
    let search_gen = core.search_gen_handle().load(Ordering::Acquire);
    let row_a = row("id:a", "plan-a.txt", &file_a);
    let row_b = row("id:b", "plan-b.txt", &file_b);
    let row_c = row("id:c", "plan-c.txt", &file_c);
    let _ = core.handle_search_worker_event(SearchWorkerEvent::ResultsReady {
        generation: search_gen,
        rows: vec![row_a.clone(), row_b.clone(), row_c.clone()],
        diagnostic: None,
    });
    assert_eq!(core.selected_index, 0);

    // User presses ArrowDown once to select row_b (index 1).
    let _ = core.handle_ui_message(UiToHost::MoveSelection { delta: 1 });
    assert_eq!(core.selected_index, 1);
    assert_eq!(core.results[core.selected_index].id, "id:b");

    // Late Lane-2 results insert two higher-scored hits above row_a, moving row_b from index 1 -> 3!
    let row_d = row("id:d", "plan-d-body.txt", &file_a);
    let row_e = row("id:e", "plan-e-body.txt", &file_c);
    let _ = core.handle_search_worker_event(SearchWorkerEvent::ResultsReady {
        generation: search_gen,
        rows: vec![row_d, row_e, row_a, row_b, row_c],
        diagnostic: None,
    });
    assert_eq!(
        core.selected_index, 3,
        "Lane-2 re-ranking must keep selection pinned to id:b at its relocated index 3"
    );
    assert_eq!(core.results[core.selected_index].id, "id:b");

    // Vanished expected_id is safely rejected; stale index 1 with matching expected_id: "id:b"
    // automatically relocates to index 3 and activates file_b instead of row_e!
    let vanished_act = core.handle_ui_message(UiToHost::Activate {
        index: 3,
        alternate: false,
        expected_id: Some("id:vanished".to_string()),
        results_gen: None,
    });
    assert!(
        vanished_act.is_empty(),
        "vanished expected_id must never activate a wrong row"
    );
    let relocated_act = core.handle_ui_message(UiToHost::Activate {
        index: 1,
        alternate: false,
        expected_id: Some("id:b".to_string()),
        results_gen: None,
    });
    let relocated_debug = format!("{relocated_act:?}");
    assert!(
        relocated_debug.contains("plan-b.txt") && !relocated_debug.contains("plan-c.txt"),
        "matching expected_id must relocate from stale index 1 to index 3 and open plan-b.txt, got: {relocated_debug}"
    );

    // 3. SettingsSnapshot completeness contract: catalog + keybindings (Windows F4 default for floating preview).
    let snap = core.settings_snapshot();
    let catalog = snap
        .settings_catalog
        .as_ref()
        .expect("settings_catalog must be populated");
    assert!(
        catalog.items.len() >= 18,
        "settings_catalog.items must be populated"
    );
    assert!(
        catalog.help.len() >= 14,
        "settings_catalog.help must be populated"
    );
    let floating = snap
        .keybindings
        .iter()
        .find(|k| k.action_id == "panel.toggle_floating_preview")
        .expect("settings snapshot must include panel.toggle_floating_preview");
    assert_eq!(floating.current_canonical.as_deref(), Some("F4"));
    assert!(!floating.is_customized);
}

#[test]
fn diagnostics_report_exports_redacted_hardware_status_panic_tail_and_events() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);

    // 1. Exporting with no path triggers the native folder picker effect.
    let pick_effs = core.handle_ui_message(UiToHost::ExportDiagnosticsReport { path: None });
    assert!(
        pick_effs
            .iter()
            .any(|e| matches!(e, HostEffect::PickDiagnosticsExport)),
        "expected PickDiagnosticsExport, got: {pick_effs:?}"
    );

    // 2. Low-frequency error handlers record into the ring buffer (including silent update checks).
    let silent_effs = core.handle_update_check_completed_with_mode(
        UpdateCheckOutcome::Error("https://u:pw@proxy.local/feed?token=tok_silent_99".into()),
        true,
    );
    assert!(
        silent_effs.is_empty(),
        "silent update check errors must stay silent in UI"
    );
    let _ = core.handle_gemma_download_finished(
        Err("failed writing C:\\Users\\Alice\\AppData\\Local\\Lumen\\Gemma2 with Bearer eyJsecret123".into()),
        false,
    );
    core.record_diagnostic(
        "ERROR",
        "ai",
        "key sk-proj-1234567890abcdef rejected for /Users/bob/private",
    );

    // 3. Regular local panic log tail is included and redacted.
    let panic_path = core.data_dir.join("lumen-win-panic.log");
    std::fs::write(
        &panic_path,
        "[1797303600] panic at src/main.rs:42: failed at C:\\Users\\Bob\\secret api_key=my_secret_key\n",
    )
    .expect("write local panic log");

    // 4. Export into a directory creates `Lumen-diagnostics-*.txt` atomically.
    let export_dir = temp.0.join("diag-out");
    std::fs::create_dir_all(&export_dir).unwrap();
    let dir_effs = core.handle_ui_message(UiToHost::ExportDiagnosticsReport {
        path: Some(export_dir.to_string_lossy().into_owned()),
    });
    assert!(
        dir_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast {
                is_error: false,
                ..
            })
        )),
        "expected non-error export toast, got: {dir_effs:?}"
    );
    let exported_file = std::fs::read_dir(&export_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("Lumen-diagnostics-") && n.ends_with(".txt"))
        })
        .expect("expected generated Lumen-diagnostics-*.txt in target directory");

    let content = std::fs::read_to_string(&exported_file).expect("read exported diagnostics");
    assert!(content.contains("# Lumen Diagnostics Report (Redacted)"));
    assert!(content.contains("Platform: windows"));
    assert!(content.contains("## Index & Watcher"));
    assert!(content.contains("## HotKey & Environment"));
    assert!(content.contains("## Offline Gemma & Embeddings"));
    assert!(content.contains("## Updater"));
    assert!(content.contains("## Recent Panic Log (Tail, Redacted)"));
    assert!(content.contains("## Recent Lifecycle & Error Events"));
    assert!(content.contains("<HOME>"));
    assert!(content.contains("Bearer <REDACTED>"));
    assert!(content.contains("<REDACTED_KEY>"));
    assert!(content.contains("api_key=<REDACTED>"));
    assert!(content.contains("token=<REDACTED>"));
    assert!(
        !content.contains("Alice"),
        "leaked Windows username: {content}"
    );
    assert!(!content.contains("Bob"), "leaked panic username: {content}");
    assert!(!content.contains("bob"), "leaked POSIX username: {content}");
    assert!(
        !content.contains("eyJsecret123"),
        "leaked Bearer token: {content}"
    );
    assert!(
        !content.contains("sk-proj-1234567890"),
        "leaked API key: {content}"
    );
    assert!(
        !content.contains("my_secret_key"),
        "leaked api_key value: {content}"
    );
    assert!(
        !content.contains("tok_silent_99"),
        "leaked token param: {content}"
    );
    assert!(!content.contains("u:pw@"), "leaked URL password: {content}");

    // 5. Symlinked panic log must be refused by OS-anchored non-reparse boundary.
    #[cfg(unix)]
    {
        let sentinel = temp.0.join("external-secret.txt");
        std::fs::write(&sentinel, "symlink-sentinel-do-not-read\n").unwrap();
        std::fs::remove_file(&panic_path).unwrap();
        std::os::unix::fs::symlink(&sentinel, &panic_path).unwrap();
        let after_symlink = core.build_diagnostics_report();
        assert!(
            !after_symlink.contains("symlink-sentinel-do-not-read"),
            "symlinked lumen-win-panic.log must never be read"
        );
    }
}

#[test]
fn clipboard_hotkey_mutual_conflict_validation_and_toggle_ux() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);

    // Enable clipboard history and record two items.
    let _ = core.handle_ui_message(UiToHost::SetClipboardConfig {
        enabled: true,
        limit: 100,
    });
    core.record_system_clipboard_change(
        10,
        false,
        Some("first clip".into()),
        Some("Notepad".into()),
    );
    core.record_system_clipboard_change(11, false, Some("second clip".into()), Some("Code".into()));

    // 1. Standalone Win/RWin rejected for secondary clipboard hotkey.
    let win_reject = core.handle_ui_message(UiToHost::SetClipboardHotKey {
        shortcut: Some("Win".into()),
    });
    assert!(win_reject.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
    )));
    assert_eq!(core.clipboard_hotkey_config(), None);

    // 2. Mutual conflict with default primary hotkey (Alt+Space) rejected.
    let same_as_main = core.handle_ui_message(UiToHost::SetClipboardHotKey {
        shortcut: Some("Alt+Space".into()),
    });
    assert!(same_as_main.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
    )));
    assert!(
        !same_as_main
            .iter()
            .any(|e| matches!(e, HostEffect::RebindClipboardHotKey(_)))
    );
    assert_eq!(core.clipboard_hotkey_config(), None);

    // 3. Valid clipboard hotkey (Ctrl+Shift+V) accepted, persisted, snapshot precedes rebind.
    let valid_clip = core.handle_ui_message(UiToHost::SetClipboardHotKey {
        shortcut: Some("Ctrl+Shift+V".into()),
    });
    let snap_pos = valid_clip
        .iter()
        .position(|e| matches!(
            e,
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                if s.clipboard_hotkey_status.as_ref().is_some_and(|st| st.shortcut == "Ctrl+Shift+V")
        ))
        .expect("SetClipboardHotKey must push SettingsSnapshot with Ctrl+Shift+V");
    let rebind_pos = valid_clip
        .iter()
        .position(|e| matches!(
            e,
            HostEffect::RebindClipboardHotKey(Some(cfg)) if cfg.format_shortcut() == "Ctrl+Shift+V"
        ))
        .expect("SetClipboardHotKey must emit RebindClipboardHotKey");
    assert!(snap_pos < rebind_pos);

    // 4. Reverse mutual conflict: setting primary hotkey to Ctrl+Shift+V must be rejected.
    let main_conflict = core.handle_ui_message(UiToHost::SetHotKey {
        modifiers: crate::hotkey::MOD_CONTROL | crate::hotkey::MOD_SHIFT,
        vk: b'V' as u32,
        double_tap: None,
    });
    assert!(main_conflict.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
    )));
    assert!(
        !main_conflict
            .iter()
            .any(|e| matches!(e, HostEffect::RebindHotKey(_)))
    );
    assert_eq!(core.hotkey_config().format_shortcut(), "Alt+Space");

    // 5. Panel keybinding conflict with clipboard hotkey rejected.
    let kb_conflict = core.handle_ui_message(UiToHost::SetKeybinding {
        action_id: "panel.toggle_inline_preview".into(),
        chord: Some("Ctrl+Shift+V".into()),
        conflict_mode: Some("reject".into()),
    });
    assert!(kb_conflict.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
    )));

    // 6. Clearing clipboard hotkey with None unregisters and clears snapshot status.
    let cleared = core.handle_ui_message(UiToHost::SetClipboardHotKey { shortcut: None });
    assert!(
        cleared
            .iter()
            .any(|e| matches!(e, HostEffect::RebindClipboardHotKey(None)))
    );
    assert_eq!(core.clipboard_hotkey_config(), None);
    assert_eq!(core.settings_snapshot().clipboard_hotkey_status, None);

    // 7. Toggle UX: hidden -> opens in clipboard mode; visible in search -> switches to clipboard;
    //    visible in clipboard -> hides panel.
    let open_effs = core.toggle_clipboard_hotkey(false, 0x7777);
    assert!(core.is_clipboard_panel_mode());
    assert!(open_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::StateUpdate {
            query,
            panel_mode,
            force_query_sync: true,
            clipboard_items,
            ..
        }) if query.is_empty() && panel_mode == "clipboard" && clipboard_items.len() == 2
    )));

    let close_effs = core.toggle_clipboard_hotkey(true, 0x8888);
    assert!(
        close_effs
            .iter()
            .any(|e| matches!(e, HostEffect::HidePanel))
    );

    // Switch from visible search mode into clipboard mode preserves previous foreground HWND.
    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: "hello".into(),
        scope_stack: vec![],
        mode: None,
        query_gen: 1,
    });
    assert!(!core.is_clipboard_panel_mode());
    let switch_effs = core.toggle_clipboard_hotkey(true, 0x9999);
    assert!(core.is_clipboard_panel_mode());
    assert!(
        !switch_effs
            .iter()
            .any(|e| matches!(e, HostEffect::HidePanel))
    );
    assert_eq!(core.last_foreground_hwnd, 0x7777);
}

#[test]
fn clipboard_edit_merge_and_delete_many_dispatch_end_to_end() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);

    let _ = core.handle_ui_message(UiToHost::SetClipboardConfig {
        enabled: true,
        limit: 100,
    });
    core.record_system_clipboard_change(20, false, Some("alpha".into()), Some("AppA".into()));
    core.record_system_clipboard_change(21, false, Some("beta".into()), Some("AppB".into()));
    core.record_system_clipboard_files(
        22,
        false,
        vec![r"C:\cloud\online-only.pdf".into()],
        Some("Explorer".into()),
    );
    let _ = core.toggle_clipboard_hotkey(false, 0x1010);

    let id_alpha = core
        .clipboard
        .items
        .iter()
        .find(|i| i.text.as_deref() == Some("alpha"))
        .unwrap()
        .id
        .clone();
    let id_beta = core
        .clipboard
        .items
        .iter()
        .find(|i| i.text.as_deref() == Some("beta"))
        .unwrap()
        .id
        .clone();
    let id_file = core
        .clipboard
        .items
        .iter()
        .find(|i| i.kind == "files")
        .unwrap()
        .id
        .clone();

    // 1. Editing non-text item fails cleanly with error toast.
    let edit_file = core.handle_ui_message(UiToHost::ClipboardEditText {
        id: id_file.clone(),
        text: "mutated".into(),
    });
    assert!(edit_file.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
    )));

    // 2. Editing text item updates store, persists, refreshes state & settings.
    let edit_ok = core.handle_ui_message(UiToHost::ClipboardEditText {
        id: id_alpha.clone(),
        text: "alpha-edited".into(),
    });
    assert_eq!(core.clipboard.get_text(&id_alpha), Some("alpha-edited"));
    assert!(
        edit_ok
            .iter()
            .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::StateUpdate { .. })))
    );
    assert!(
        edit_ok
            .iter()
            .any(|e| matches!(e, HostEffect::SendToSettings(HostToUi::SettingsSnapshot(_))))
    );

    // 3. Merging in caller order [id_alpha, id_file(skipped), id_beta] with copy_after=true
    //    keeps originals, selects merged item, and emits HostEffect::CopyText.
    let merge_effs = core.handle_ui_message(UiToHost::ClipboardMerge {
        ids: vec![id_alpha.clone(), id_file.clone(), id_beta.clone()],
        separator: "\n---\n".into(),
        copy_after: true,
    });
    assert!(merge_effs.iter().any(|e| matches!(
        e,
        HostEffect::CopyText { text, .. } if text == "alpha-edited\n---\nbeta"
    )));
    assert_eq!(
        core.clipboard.items[0].text.as_deref(),
        Some("alpha-edited\n---\nbeta")
    );
    assert!(core.clipboard.get_item(&id_alpha).is_some());
    assert!(core.clipboard.get_item(&id_beta).is_some());

    // 4. Batch delete removes selected entries and persists.
    let del_effs = core.handle_ui_message(UiToHost::ClipboardDeleteMany {
        ids: vec![id_alpha.clone(), id_file.clone()],
    });
    assert!(del_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast {
            is_error: false,
            ..
        })
    )));
    assert!(core.clipboard.get_item(&id_alpha).is_none());
    assert!(core.clipboard.get_item(&id_file).is_none());
    assert!(core.clipboard.get_item(&id_beta).is_some());
}

#[test]
fn rejected_hotkey_rebind_resumes_recording_and_reset_all_guards_clipboard_hotkey() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);

    // Bind a valid clipboard hotkey (Ctrl+Shift+V).
    let _ = core.handle_ui_message(UiToHost::SetClipboardHotKey {
        shortcut: Some("Ctrl+Shift+V".into()),
    });

    // 1. Every rejected SetHotKey while hotkey_recording=true MUST clear flag & emit SetHotKeyRecording(false).
    for rejected in [
        // Invalid (unmodified letter)
        UiToHost::SetHotKey {
            modifiers: 0,
            vk: b'A' as u32,
            double_tap: None,
        },
        // Mutual conflict with clipboard hotkey (Ctrl+Shift+V)
        UiToHost::SetHotKey {
            modifiers: crate::hotkey::MOD_CONTROL | crate::hotkey::MOD_SHIFT,
            vk: b'V' as u32,
            double_tap: None,
        },
        // Panel conflict (Ctrl+Y default inline preview)
        UiToHost::SetHotKey {
            modifiers: crate::hotkey::MOD_CONTROL,
            vk: b'Y' as u32,
            double_tap: None,
        },
    ] {
        let _ = core.handle_ui_message(UiToHost::SetHotKeyRecording { active: true });
        assert!(core.hotkey_recording);
        let effs = core.handle_ui_message(rejected);
        assert!(
            !core.hotkey_recording,
            "rejected SetHotKey must clear hotkey_recording"
        );
        assert!(
            effs.iter()
                .any(|e| matches!(e, HostEffect::SetHotKeyRecording(false))),
            "rejected SetHotKey must emit SetHotKeyRecording(false) to restore paused global hotkeys: {effs:?}"
        );
    }

    // 2. Every rejected SetClipboardHotKey while panel_keybinding_recording=true MUST clear flag & emit SetPanelKeybindingRecording(false).
    for rejected in [
        UiToHost::SetClipboardHotKey {
            shortcut: Some("NotAKey".into()),
        },
        UiToHost::SetClipboardHotKey {
            shortcut: Some("Win".into()),
        },
        UiToHost::SetClipboardHotKey {
            shortcut: Some("Alt+Space".into()),
        },
        UiToHost::SetClipboardHotKey {
            shortcut: Some("Ctrl+Y".into()),
        },
    ] {
        let _ = core.handle_ui_message(UiToHost::SetPanelKeybindingRecording { active: true });
        assert!(core.panel_keybinding_recording);
        let effs = core.handle_ui_message(rejected);
        assert!(
            !core.panel_keybinding_recording,
            "rejected SetClipboardHotKey must clear panel_keybinding_recording"
        );
        assert!(
            effs.iter()
                .any(|e| matches!(e, HostEffect::SetPanelKeybindingRecording(false))),
            "rejected SetClipboardHotKey must emit SetPanelKeybindingRecording(false) to restore paused global hotkeys: {effs:?}"
        );
    }

    // 3. ResetAllKeybindings rejects if a restored default collides with active clipboard_hotkey.
    let _ = core.handle_ui_message(UiToHost::SetKeybinding {
        action_id: "panel.toggle_inline_preview".into(),
        chord: None,
        conflict_mode: Some("reject".into()),
    });
    let bind_ctrl_y = core.handle_ui_message(UiToHost::SetClipboardHotKey {
        shortcut: Some("Ctrl+Y".into()),
    });
    assert!(bind_ctrl_y.iter().any(|e| matches!(
        e,
        HostEffect::RebindClipboardHotKey(Some(cfg)) if cfg.format_shortcut() == "Ctrl+Y"
    )));

    let blocked_reset = core.handle_ui_message(UiToHost::ResetAllKeybindings);
    assert!(
        blocked_reset.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
        )),
        "ResetAllKeybindings must reject when a default panel chord collides with clipboard_hotkey"
    );
    assert!(
        core.settings()
            .keybindings
            .contains_key("panel.toggle_inline_preview"),
        "existing non-colliding keybinding overrides must be preserved on rejected reset"
    );

    // Clearing clipboard_hotkey allows ResetAllKeybindings to succeed cleanly.
    let _ = core.handle_ui_message(UiToHost::SetClipboardHotKey { shortcut: None });
    let ok_reset = core.handle_ui_message(UiToHost::ResetAllKeybindings);
    assert!(ok_reset.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast {
            is_error: false,
            ..
        })
    )));
    assert!(core.settings().keybindings.is_empty());
}

#[test]
fn issue_93_allow_lan_http_host_core_plumbing_and_validation() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);
    core.set_settings_window_visible(true);

    // 1. Safe default: allow_lan_http == false, RFC 1918 AI provider is rejected.
    assert!(!core.settings().allow_lan_http);
    assert!(!core.settings_snapshot().allow_lan_http);

    let rejected_lan = core.handle_ui_message(UiToHost::SaveAiProvider {
        id: None,
        name: "LAN Ollama".to_string(),
        base_url: "http://192.168.1.50:11434/v1".to_string(),
        model: "qwen3".to_string(),
        api_format: Some("openai_chat".to_string()),
        api_key: None,
        clear_api_key: false,
        set_active: true,
    });
    assert!(
        rejected_lan.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
        )),
        "RFC 1918 HTTP provider must be rejected while allow_lan_http is false"
    );
    assert!(core.settings().ai_providers.is_empty());

    // 2. Opt in via SetAllowLanHttp { enabled: true } -> persisted, snapshot updated, RFC 1918 accepted.
    let enable_eff = core.handle_ui_message(UiToHost::SetAllowLanHttp { enabled: true });
    assert!(core.settings().allow_lan_http);
    assert!(enable_eff.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s)) if s.allow_lan_http
    )));

    let saved_lan = core.handle_ui_message(UiToHost::SaveAiProvider {
        id: None,
        name: "LAN Ollama".to_string(),
        base_url: "http://192.168.1.50:11434/v1".to_string(),
        model: "qwen3".to_string(),
        api_format: Some("openai_chat".to_string()),
        api_key: None,
        clear_api_key: false,
        set_active: true,
    });
    assert!(
        saved_lan.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast {
                is_error: false,
                ..
            })
        )),
        "RFC 1918 HTTP provider must be accepted when allow_lan_http is true"
    );
    let agent_provider = core
        .active_agent_provider()
        .expect("active agent provider present");
    assert_eq!(agent_provider.base_url, "http://192.168.1.50:11434/v1");
    assert!(
        agent_provider.allow_lan_http,
        "AgentProviderConfig.allow_lan_http must reflect settings.allow_lan_http"
    );

    // 3. Public IP / metadata HTTP remain strictly rejected even when allow_lan_http is true.
    for bad_url in [
        "http://8.8.8.8:8000/v1",
        "http://169.254.169.254/v1",
        "http://0.0.0.0:11434/v1",
        "http://example.com/v1",
    ] {
        let rej = core.handle_ui_message(UiToHost::SaveAiProvider {
            id: None,
            name: "Bad".to_string(),
            base_url: bad_url.to_string(),
            model: "qwen3".to_string(),
            api_format: Some("openai_chat".to_string()),
            api_key: None,
            clear_api_key: false,
            set_active: false,
        });
        assert!(
            rej.iter().any(|e| matches!(
                e,
                HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
            )),
            "must reject {bad_url} even when allow_lan_http is true"
        );
    }

    // 4. Disabling allow_lan_http updates AgentProviderConfig immediately.
    let _ = core.handle_ui_message(UiToHost::SetAllowLanHttp { enabled: false });
    assert!(!core.settings().allow_lan_http);
    assert!(!core.active_agent_provider().unwrap().allow_lan_http);
}

#[test]
fn issue_94_double_tap_hotkey_dispatch_rebind_and_clipboard_guard() {
    use lumen_domain::double_tap::DoubleTapModifier;

    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);
    core.set_settings_window_visible(true);

    // 1. Bind all 4 double-tap modifiers via SetHotKey { double_tap: Some(...) }.
    for (spec, expected_mod) in [
        ("Double+Ctrl", DoubleTapModifier::Control),
        ("Double+Alt", DoubleTapModifier::Alt),
        ("Double+Shift", DoubleTapModifier::Shift),
        ("Double+Win", DoubleTapModifier::Super),
    ] {
        let effs = core.handle_ui_message(UiToHost::SetHotKey {
            modifiers: 0,
            vk: 0,
            double_tap: Some(spec.to_string()),
        });
        assert!(
            effs.iter().any(|e| matches!(
                e,
                HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
                    if s.hotkey_double_tap.as_deref() == Some(spec)
                        && s.hotkey_status.as_ref().is_some_and(|st| st.shortcut == spec)
            )),
            "SetHotKey({spec}) must push SettingsSnapshot with hotkey_double_tap"
        );
        assert!(
            effs.iter().any(|e| matches!(
                e,
                HostEffect::RebindHotKey(cfg)
                    if cfg == &HotKeyConfig::from_double_tap(expected_mod) && cfg.is_double_tap()
            )),
            "SetHotKey({spec}) must emit RebindHotKey with double-tap config"
        );
    }

    // 2. Invalid double-tap token is rejected without emitting RebindHotKey.
    let bad = core.handle_ui_message(UiToHost::SetHotKey {
        modifiers: 0,
        vk: 0,
        double_tap: Some("Double+Space".to_string()),
    });
    assert!(bad.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
    )));
    assert!(!bad.iter().any(|e| matches!(e, HostEffect::RebindHotKey(_))));

    // 3. Double-tap modifier is rejected for Clipboard History global hotkey.
    let bad_clip = core.handle_ui_message(UiToHost::SetClipboardHotKey {
        shortcut: Some("Double+Ctrl".to_string()),
    });
    assert!(bad_clip.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
    )));
    assert!(core.clipboard_hotkey_config().is_none());

    // 4. Switching back to standard Alt+Space clears hotkey_double_tap cleanly.
    let back = core.handle_ui_message(UiToHost::SetHotKey {
        modifiers: crate::hotkey::MOD_ALT,
        vk: 0x20,
        double_tap: None,
    });
    assert!(back.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
            if s.hotkey_double_tap.is_none()
                && s.hotkey_status.as_ref().is_some_and(|st| st.shortcut == "Alt+Space")
    )));
    assert_eq!(core.hotkey_config(), HotKeyConfig::default());
}

#[test]
fn issue_93_save_ai_provider_accepts_offline_mdns_local_without_dns() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);
    core.set_settings_window_visible(true);

    // 1. With allow_lan_http == false, offline .local endpoint is rejected immediately.
    let rejected_default = core.handle_ui_message(UiToHost::SaveAiProvider {
        id: None,
        name: "Offline NAS".to_string(),
        base_url: "http://offline-nas-test.local:11434/v1".to_string(),
        model: "qwen3".to_string(),
        api_format: Some("openai_chat".to_string()),
        api_key: None,
        clear_api_key: false,
        set_active: true,
    });
    assert!(
        rejected_default.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
        )),
        "offline .local HTTP must be rejected when allow_lan_http is false"
    );
    assert!(core.settings().ai_providers.is_empty());

    // 2. With allow_lan_http == true, offline .local endpoint saves cleanly without blocking DNS.
    let _ = core.handle_ui_message(UiToHost::SetAllowLanHttp { enabled: true });
    let saved_mdns = core.handle_ui_message(UiToHost::SaveAiProvider {
        id: None,
        name: "Offline NAS".to_string(),
        base_url: "http://offline-nas-test.local:11434/v1".to_string(),
        model: "qwen3".to_string(),
        api_format: Some("openai_chat".to_string()),
        api_key: None,
        clear_api_key: false,
        set_active: true,
    });
    assert!(
        saved_mdns.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::Toast {
                is_error: false,
                ..
            })
        )),
        "offline .local HTTP must succeed on save via syntax-only validation when allow_lan_http is true"
    );
    assert_eq!(
        core.settings()
            .active_ai_provider()
            .map(|p| p.base_url.as_str()),
        Some("http://offline-nas-test.local:11434/v1")
    );

    // 3. Public IP and cloud metadata HTTP remain rejected even when allow_lan_http == true.
    for bad_url in ["http://8.8.8.8:11434/v1", "http://169.254.169.254/v1"] {
        let rej = core.handle_ui_message(UiToHost::SaveAiProvider {
            id: None,
            name: "Blocked".to_string(),
            base_url: bad_url.to_string(),
            model: "qwen3".to_string(),
            api_format: Some("openai_chat".to_string()),
            api_key: None,
            clear_api_key: false,
            set_active: false,
        });
        assert!(
            rej.iter().any(|e| matches!(
                e,
                HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
            )),
            "{bad_url} must remain rejected even when allow_lan_http is true"
        );
    }
}

#[test]
fn clipboard_shortcut_is_independent_and_keeps_target_while_filtering() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);
    let launcher = core.hotkey_config();
    core.handle_ui_message(UiToHost::SetClipboardHotKey {
        shortcut: Some("Ctrl+Alt+V".into()),
    });
    assert!(core.settings().clipboard_hotkey.is_some());
    assert_eq!(core.hotkey_config(), launcher);
    core.handle_ui_message(UiToHost::SetClipboardConfig {
        enabled: true,
        limit: 50,
    });
    core.record_system_clipboard_change(301, false, Some("abc invoice".into()), None);
    core.record_system_clipboard_change(302, false, Some("other".into()), None);
    core.prepare_for_instant_show(123, None);
    core.open_clipboard_history();
    assert_eq!(core.results.len(), 2);
    assert!(
        matches!(core.state_update_message(), HostToUi::StateUpdate { query, panel_mode, .. } if query.is_empty() && panel_mode == "clipboard")
    );
    core.handle_query_changed("abc".into(), vec![], Some("clipboard".into()), 1);
    assert!(core.is_clipboard_panel_mode());
    assert_eq!(core.last_foreground_hwnd, 123);
    assert_eq!(core.results.len(), 1);
    let effects = core.handle_ui_message(UiToHost::Activate {
        index: 0,
        alternate: false,
        expected_id: None,
        results_gen: None,
    });
    assert!(effects.iter().any(|effect| matches!(effect, HostEffect::PasteClipboardItem { item, target_hwnd: 123, clip_ids } if clip_ids == std::slice::from_ref(&item.id) && item.text.as_deref() == Some("abc invoice"))));
    assert!(!core.is_clipboard_panel_mode());
    core.handle_ui_message(UiToHost::SetClipboardHotKey { shortcut: None });
    assert_eq!(core.settings().clipboard_hotkey, None);
}

#[test]
fn multi_clip_paste_uses_visible_order_and_rejects_stale_ids() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);
    core.handle_ui_message(UiToHost::SetClipboardConfig {
        enabled: true,
        limit: 50,
    });
    for (seq, value) in [(301, "a"), (302, "b"), (303, "c")] {
        core.record_system_clipboard_change(seq, false, Some(value.into()), None);
    }
    core.prepare_for_instant_show(123, None);
    core.open_clipboard_history();
    let ids = vec![core.results[2].id.clone(), core.results[0].id.clone()];
    assert!(
        core.paste_clips(ids.clone(), core.results_gen + 1, false)
            .is_empty()
    );
    let repeat = core.paste_clips(ids.clone(), core.results_gen, true);
    assert!(matches!(
        &repeat[0],
        HostEffect::PasteAndReturn {
            target_hwnd: 123,
            ..
        }
    ));
    assert!(core.is_clipboard_panel_mode());
    let effects = core.paste_clips(ids, core.results_gen, false);
    assert!(
        matches!(&effects[0], HostEffect::PasteClipboardItem { item, target_hwnd: 123, clip_ids } if clip_ids.len() == 2 && item.text.as_deref() == Some("c\r\na"))
    );
}

#[test]
fn mixed_clip_paste_keeps_image_instead_of_substituting_media_path() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);
    core.handle_ui_message(UiToHost::SetClipboardConfig {
        enabled: true,
        limit: 50,
    });
    core.record_system_clipboard_change(301, false, Some("caption".into()), None);
    let png = crate::clipboard::encode_png_rgba(2, 2, &[255u8; 16]).unwrap();
    core.record_system_clipboard_image(302, false, png, None, None);
    core.prepare_for_instant_show(123, None);
    core.open_clipboard_history();
    for reopen in [true, false] {
        let ids = core
            .results
            .iter()
            .rev()
            .map(|row| row.id.clone())
            .collect();
        let effects = core.paste_clips(ids, core.results_gen, reopen);
        assert!(
            matches!(&effects[..], [HostEffect::PasteMixed { clips, target_hwnd: 123, reopen: again }]
            if *again == reopen && clips.len() == 2 && clips[0].kind == "image" && clips[1].text.as_deref() == Some("caption"))
        );
    }
}

#[test]
fn multi_image_paste_routes_to_paste_mixed_not_internal_file_paths() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);
    core.handle_ui_message(UiToHost::SetClipboardConfig {
        enabled: true,
        limit: 50,
    });
    let png1 = crate::clipboard::encode_png_rgba(2, 2, &[255u8; 16]).unwrap();
    let png2 = crate::clipboard::encode_png_rgba(2, 2, &[0u8; 16]).unwrap();
    core.record_system_clipboard_image(401, false, png1, None, None);
    core.record_system_clipboard_image(402, false, png2, None, None);
    core.prepare_for_instant_show(123, None);
    core.open_clipboard_history();
    assert_eq!(core.results.len(), 2);
    let ids = core.results.iter().map(|row| row.id.clone()).collect();
    let effects = core.paste_clips(ids, core.results_gen, false);
    assert!(
        matches!(&effects[..], [HostEffect::PasteMixed { clips, target_hwnd: 123, reopen: false }]
            if clips.len() == 2 && clips.iter().all(|c| c.kind == "image")),
        "selecting 2 images must route to PasteMixed, not file paths: {effects:?}"
    );
}

#[test]
fn manual_cleanup_preserves_pins_and_checks_kind_and_paste_age_together() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);
    let old = core.clipboard.record_text("old", 10).unwrap();
    let pin = core.clipboard.record_text("pinned", 20).unwrap();
    core.clipboard.toggle_pin(&pin.id);
    let recent = core.clipboard.record_text("recent", 30).unwrap();
    let png = crate::clipboard::encode_png_rgba(2, 2, &[255u8; 16]).unwrap();
    let image = core.clipboard.record_image(&png, None, None, 20).unwrap();
    core.note_clips_pasted(std::slice::from_ref(&recent.id), 100);
    let preview = core.handle_ui_message(UiToHost::CountClips {
        request_id: 42,
        before_ms: 80,
        kind: "text".into(),
    });
    assert!(matches!(
        &preview[..],
        [HostEffect::SendToSettings(HostToUi::ClipCount {
            request_id: 42,
            count: 1
        })]
    ));
    assert!(core.clipboard.get_item(&old.id).is_some());
    let result = core.handle_ui_message(UiToHost::CleanClips {
        before_ms: 80,
        kind: "text".into(),
    });
    assert!(result.iter().any(|effect| matches!(effect,
        HostEffect::SendToSettings(HostToUi::Toast { message, is_error: false }) if message.contains('1'))));
    assert!(core.clipboard.get_item(&old.id).is_none());
    assert!(core.clipboard.get_item(&image.id).is_some());
    assert_eq!(
        core.clipboard.get_item(&recent.id).unwrap().last_pasted_ms,
        Some(100)
    );
    core.handle_ui_message(UiToHost::CleanClips {
        before_ms: u64::MAX,
        kind: "all".into(),
    });
    assert_eq!(core.clipboard.items.len(), 1);
    assert_eq!(core.clipboard.items[0].id, pin.id);
}

#[test]
fn mft_volume_to_view_preserves_is_external() {
    let internal = NtfsVolumeInfo {
        drive_letter: "D:".to_string(),
        root_path: r"D:\".to_string(),
        volume_label: "Data".to_string(),
        filesystem: "NTFS".to_string(),
        mft_accessible: false,
        usn_journal_readable: true,
        access_state: MftAccessState::RequiresElevation,
        fallback_reason: None,
        is_external: false,
    };
    let external = NtfsVolumeInfo {
        drive_letter: "E:".to_string(),
        root_path: r"E:\".to_string(),
        volume_label: "USB SSD".to_string(),
        filesystem: "NTFS".to_string(),
        mft_accessible: false,
        usn_journal_readable: false,
        access_state: MftAccessState::RequiresElevation,
        fallback_reason: None,
        is_external: true,
    };
    let internal_view = mft_volume_to_view(&internal);
    let external_view = mft_volume_to_view(&external);
    assert!(!internal_view.is_external);
    assert!(internal_view.usn_journal_readable);
    assert!(!internal_view.mft_accessible);
    assert!(external_view.is_external);
    assert!(!external_view.usn_journal_readable);
}

#[test]
fn delete_gemma_assets_state_machine_respects_download_guard_and_backend() {
    let temp = create_smoke_temp_dir().unwrap();
    let gemma_dir = temp.0.join("Gemma2");
    fs::create_dir_all(&gemma_dir).unwrap();
    let mut core = make_host_core(&temp.0);
    core.gemma_home_override = Some(gemma_dir.clone());
    core.settings_mut().gemma_semantic_enabled = true;
    core.settings_mut().embedding_backend = "gemma".to_string();

    // Blocked while downloading.
    core.gemma_downloading = true;
    let blocked = core.handle_ui_message(UiToHost::DeleteGemmaAssets {
        target: GemmaUninstallTarget::Text,
    });
    assert!(!core.gemma_uninstalling);
    assert!(
        !blocked
            .iter()
            .any(|e| matches!(e, HostEffect::DeleteGemmaAssets { .. }))
    );
    assert!(
        blocked
            .iter()
            .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::Toast { .. })))
    );
    core.gemma_downloading = false;

    // Transitions to uninstalling and emits DeleteGemmaAssets effect.
    let start_eff = core.handle_ui_message(UiToHost::DeleteGemmaAssets {
        target: GemmaUninstallTarget::Text,
    });
    assert!(core.gemma_uninstalling);
    assert!(start_eff.iter().any(|e| matches!(
        e,
        HostEffect::DeleteGemmaAssets {
            target: GemmaUninstallTarget::Text,
            gemma_home,
        } if gemma_home == &gemma_dir
    )));
    assert!(start_eff.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s)) if s.gemma_status.uninstalling
    )));

    // Duplicate requests while uninstalling are ignored.
    assert!(
        core.handle_ui_message(UiToHost::DeleteGemmaAssets {
            target: GemmaUninstallTarget::All,
        })
        .is_empty()
    );

    // Download / index / import are blocked while uninstalling.
    let dl_blocked = core.handle_ui_message(UiToHost::DownloadGemmaAssets {
        include_projector: true,
    });
    assert!(!core.gemma_downloading);
    assert!(
        !dl_blocked
            .iter()
            .any(|e| matches!(e, HostEffect::StartGemmaDownload { .. }))
    );
    let idx_blocked = core.handle_ui_message(UiToHost::TriggerGemmaIndex);
    assert!(!core.gemma_indexing);
    assert!(
        !idx_blocked
            .iter()
            .any(|e| matches!(e, HostEffect::TriggerGemmaIndex))
    );

    // Successful deletion clears uninstalling and disables built-in semantic toggle when model is gone.
    let ok_eff = core.handle_gemma_assets_deleted(
        GemmaUninstallTarget::Text,
        Ok(GemmaUninstallReport {
            removed_model: true,
            removed_projector: true,
            removed_runtime: true,
            reclaimed_bytes: 898_000_000,
        }),
    );
    assert!(!core.gemma_uninstalling);
    assert!(!core.settings.gemma_semantic_enabled);
    assert!(ok_eff.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s))
            if !s.gemma_status.uninstalling && !s.gemma_semantic_enabled
    )));
    assert!(
        ok_eff
            .iter()
            .any(|e| matches!(e, HostEffect::RefreshSettingsProbes))
    );
    assert!(ok_eff.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast { is_error: false, message }) if message.contains("898 MB")
    )));

    // Error completion clears uninstalling and emits error toast.
    core.gemma_uninstalling = true;
    let err_eff = core.handle_gemma_assets_deleted(
        GemmaUninstallTarget::Image,
        Err("sharing violation".to_string()),
    );
    assert!(!core.gemma_uninstalling);
    assert!(err_eff.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast { is_error: true, message }) if message.contains("sharing violation")
    )));

    // local_openai backend preserves gemma_semantic_enabled when local Gemma model is deleted.
    core.settings_mut().embedding_backend = "local_openai".to_string();
    core.settings_mut().gemma_semantic_enabled = true;
    let _ = core.handle_gemma_assets_deleted(
        GemmaUninstallTarget::Text,
        Ok(GemmaUninstallReport {
            removed_model: true,
            removed_projector: false,
            removed_runtime: true,
            reclaimed_bytes: 320_000_000,
        }),
    );
    assert!(core.settings.gemma_semantic_enabled);
}

#[test]
fn hidden_prewarm_dom_ready_defers_refresh_and_wake_metric_commits_once() {
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);

    // Seed a non-zero results_gen and query_gen, then simulate hidden prewarm Ready.
    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: "draft".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 3,
    });
    let prev_results_gen = core.results_gen;
    core.mark_main_dom_ready_hidden();
    assert!(core.is_main_dom_ready());
    assert_eq!(core.client_query_gen, 0);
    // mark_main_dom_ready_hidden must NOT call refresh_results().
    assert_eq!(core.results_gen, prev_results_gen);
    assert!(core.pending_force_query_sync.load(Ordering::Acquire));

    // Real show consumes force_query_sync and attaches wake_id once (not on subsequent ambient updates).
    let t0 = Instant::now();
    let wake_id = core.wake_telemetry_mut().begin_wake(
        crate::webview::WakeStartMode::Prewarmed,
        crate::webview::WakeTriggerKind::Search,
        t0,
    );
    core.set_pending_wake_id(Some(wake_id));
    let HostToUi::StateUpdate {
        force_query_sync,
        wake_id: msg_wake_id,
        ..
    } = core.state_update_message()
    else {
        panic!("expected StateUpdate");
    };
    assert!(force_query_sync);
    assert_eq!(msg_wake_id, Some(wake_id));

    let HostToUi::StateUpdate {
        wake_id: ambient_wake_id,
        ..
    } = core.state_update_message()
    else {
        panic!("expected ambient StateUpdate");
    };
    assert_eq!(ambient_wake_id, None);

    // Host records wake_metric receipt with zero emitted effects; duplicate receipt is ignored.
    core.wake_telemetry_mut()
        .record_host_state_sent(wake_id, t0 + Duration::from_millis(1));
    core.wake_telemetry_mut()
        .record_hwnd_visible(wake_id, t0 + Duration::from_millis(2));
    let eff = core.handle_ui_message(UiToHost::WakeMetric {
        wake_id,
        input_ready_us: Some(450),
        first_results_us: Some(300),
        first_frame_proxy_us: Some(16_200),
        result_count: 4,
    });
    assert!(eff.is_empty());
    assert_eq!(core.wake_telemetry().len(), 1);
    let _ = core.handle_ui_message(UiToHost::WakeMetric {
        wake_id,
        input_ready_us: Some(999),
        first_results_us: Some(999),
        first_frame_proxy_us: Some(99_999),
        result_count: 99,
    });
    assert_eq!(core.wake_telemetry().len(), 1);
    let summary = core.wake_telemetry().summary(
        Some(crate::webview::WakeStartMode::Prewarmed),
        Some(crate::webview::WakeTriggerKind::Search),
    );
    assert_eq!(summary.total_samples, 1);
    assert_eq!(summary.js_input_ready.p50_us, 450);
    assert_eq!(summary.js_first_frame_proxy.p99_us, 16_200);
}

#[test]
fn preview_session_continuous_browse_disables_cloud_download_and_cancels_on_close() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "lumen-win-ql-session-{}-{nanos}",
        std::process::id()
    ));
    fs::create_dir_all(&root).unwrap();
    let f1 = root.join("a.pdf");
    let f2 = root.join("b.pdf");
    let f3 = root.join("c.pdf");
    for f in [&f1, &f2, &f3] {
        fs::write(f, b"%PDF-1.7\n").unwrap();
    }

    let mut core = make_host_core(&root);
    let open_effs = core.open_explorer_quicklook_snapshot(
        vec![
            f1.display().to_string(),
            f2.display().to_string(),
            f3.display().to_string(),
        ],
        12345,
    );
    assert_eq!(core.preview_session().owner_hwnd, 12345);
    assert_eq!(core.preview_session().snapshot_paths.len(), 3);
    assert_eq!(core.preview_session().snapshot_index, 0);
    let gen0 = open_effs
        .iter()
        .find_map(|e| match e {
            HostEffect::StartPreviewRender { generation, .. } => Some(*generation),
            _ => None,
        })
        .expect("initial render effect");

    let nav_down = core.handle_ui_message(UiToHost::NavigateFloatingPreview { delta: 1 });
    assert_eq!(core.preview_session().snapshot_index, 1);
    let (gen1, path1, allow_dl1) = nav_down
        .iter()
        .find_map(|e| match e {
            HostEffect::StartPreviewRender {
                generation,
                path,
                allow_cloud_download,
                ..
            } => Some((*generation, path.clone(), *allow_cloud_download)),
            _ => None,
        })
        .expect("nav down render effect");
    assert!(gen1 > gen0);
    assert_eq!(path1, f2.display().to_string());
    assert!(
        !allow_dl1,
        "continuous browsing must strictly set allow_cloud_download=false"
    );

    // Clamping at boundaries emits no redundant render.
    let _ = core.handle_ui_message(UiToHost::NavigateFloatingPreview { delta: 1 });
    assert_eq!(core.preview_session().snapshot_index, 2);
    assert!(
        core.handle_ui_message(UiToHost::NavigateFloatingPreview { delta: 1 })
            .is_empty()
    );

    // Closing floating preview cancels in-flight render generation and resets session state.
    let close = core.handle_ui_message(UiToHost::CloseFloatingPreview);
    assert!(
        close
            .iter()
            .any(|e| matches!(e, HostEffect::HideFloatingPreview))
    );
    assert!(!core.floating_preview_open());
    assert_eq!(core.preview_session().owner_hwnd, 0);
    assert!(core.preview_session().snapshot_paths.is_empty());
    assert!(core.preview_render_gen_handle().load(Ordering::Acquire) > gen1);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn quick_switch_mru_priority_cap_receipt_gating_and_safe_clipboard_filter() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("lumen-win-qs-mru-{}-{nanos}", std::process::id()));
    let valid_clip_dir = root.join("clip-target");
    let plain_file = root.join("not-a-dir.txt");
    fs::create_dir_all(&valid_clip_dir).unwrap();
    fs::write(&plain_file, b"hello").unwrap();

    // safe_clipboard_folder_candidate accepts real local dir, rejects file/relative/multiline/symlink.
    assert!(safe_clipboard_folder_candidate(&valid_clip_dir.display().to_string()).is_some());
    assert!(safe_clipboard_folder_candidate(&plain_file.display().to_string()).is_none());
    assert!(safe_clipboard_folder_candidate("relative/path").is_none());
    assert!(safe_clipboard_folder_candidate("/tmp\n/other").is_none());
    #[cfg(unix)]
    {
        let link_dir = root.join("link-dir");
        std::os::unix::fs::symlink(&valid_clip_dir, &link_dir).unwrap();
        assert!(safe_clipboard_folder_candidate(&link_dir.display().to_string()).is_none());
    }

    // Priority: pinned -> explorer -> mru (<=8) -> clipboard dir, total capped at 12.
    let pinned = vec![
        QuickSwitchFolder {
            name: "Pin1".into(),
            path: r"C:\Pin1".into(),
            pinned: true,
        },
        QuickSwitchFolder {
            name: "Pin2".into(),
            path: r"C:\Pin2".into(),
            pinned: true,
        },
    ];
    let explorer = vec![
        QuickSwitchFolder {
            name: "ExpDup".into(),
            path: r"c:\pin1\".into(),
            pinned: false,
        },
        QuickSwitchFolder {
            name: "Exp1".into(),
            path: r"D:\Exp1".into(),
            pinned: false,
        },
        QuickSwitchFolder {
            name: "Exp2".into(),
            path: r"D:\Exp2".into(),
            pinned: false,
        },
    ];
    let mru: Vec<QuickSwitchFolder> = (1..=10)
        .map(|i| QuickSwitchFolder {
            name: format!("Mru{i}"),
            path: format!(r"E:\Mru{i}"),
            pinned: false,
        })
        .collect();
    let clip = QuickSwitchFolder {
        name: "ClipDir".into(),
        path: r"F:\Clip".into(),
        pinned: false,
    };
    let merged = merge_quick_switch_folders_with_mru(&pinned, explorer, &mru, Some(&clip));
    assert_eq!(merged.len(), MAX_QUICK_SWITCH_CANDIDATES);
    assert_eq!(merged[0].path, r"C:\Pin1");
    assert_eq!(merged[1].path, r"C:\Pin2");
    assert_eq!(merged[2].path, r"D:\Exp1");
    assert_eq!(merged[3].path, r"D:\Exp2");
    assert_eq!(merged[4].path, r"E:\Mru1");
    assert_eq!(merged[11].path, r"E:\Mru8");

    // Failed Quick Switch does NOT record MRU or frecency; verified success DOES record MRU (capped at 8).
    let mut core = make_host_core(&root);
    core.handle_quick_switch_completed(
        Path::new(r"Z:\Aborted"),
        true,
        &SwitchOutcome::AbortedFocusLost,
    );
    assert!(core.quick_switch_mru().is_empty());

    for i in 1..=10 {
        let p = format!(r"Z:\Dir{i}");
        core.handle_quick_switch_completed(Path::new(&p), true, &SwitchOutcome::SwitchedFolder);
    }
    assert_eq!(core.quick_switch_mru().len(), MAX_QUICK_SWITCH_MRU);
    assert_eq!(core.quick_switch_mru()[0].path, r"Z:\Dir10");
    assert_eq!(core.quick_switch_mru()[7].path, r"Z:\Dir3");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn mft_toggle_syncs_engine_policy_without_immediate_reindex_and_incomplete_db_not_ready() {
    let temp = create_smoke_temp_dir().unwrap();
    let dir = &temp.0;
    let db_path = dir.join("index.sqlite");
    let engine = EngineHandle::open(&db_path).expect("engine");
    let settings = WinSettings {
        mft_acceleration_enabled: false,
        ..WinSettings::default()
    };
    let mut core = HostCore::new(
        engine.clone(),
        AppCatalog::default(),
        settings,
        dir.join("settings.json"),
        Box::new(NoopDialogAdapter),
        false,
        "zh-CN".to_string(),
    );

    // 1. Initialized from WinSettings on startup.
    assert!(!core.engine().mft_enabled());

    // 2. Toggling SetMftAcceleration updates runtime engine policy WITHOUT starting an immediate scan.
    let eff = core.handle_ui_message(UiToHost::SetMftAcceleration { enabled: true });
    assert!(core.engine().mft_enabled());
    assert!(core.settings().mft_acceleration_enabled);
    assert!(
        !core.engine().cached_status().indexing,
        "toggling MFT acceleration must not trigger an immediate full scan"
    );
    assert!(eff.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(snap))
            if snap.mft_acceleration_enabled && snap.mft_status.enabled
    )));

    let _ = core.handle_ui_message(UiToHost::SetMftAcceleration { enabled: false });
    assert!(!core.engine().mft_enabled());
    assert!(!core.engine().cached_status().indexing);

    // 3. A DB file that exists with a `scan` row AND an active `watch_win_initial_build_v1`
    //    marker must NEVER report `ready: true`.
    let root = dir.join("root");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("a.txt"), "hello").unwrap();
    let scope = lumen::Scope {
        roots: vec![root],
        ..lumen::Scope::default()
    };
    lumen::scan(&db_path, &scope).unwrap();
    assert!(lumen::index_is_complete(&db_path));
    let _ = engine.reload();
    assert!(engine.refresh_cached_status().ready);

    // Inject incomplete building marker to simulate crash mid-rebuild.
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute(
            "INSERT INTO info(key,value) VALUES('watch_win_initial_build_v1','{\"building\":true}')",
            [],
        )
        .unwrap();
    }
    assert!(!lumen::index_is_complete(&db_path));
    assert!(
        !engine.refresh_cached_status().ready,
        "incomplete building database must not falsely report ready=true"
    );
}

#[test]
fn set_file_indexing_enabled_persists_disables_files_keeps_calc_and_no_error_banner() {
    let temp = create_smoke_temp_dir().unwrap();
    let dir = &temp.0;
    let root = dir.join("docs");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("roadmap_notes.txt"), "launch milestones").unwrap();
    let db_path = dir.join("index.sqlite");
    let settings_path = dir.join("settings.json");

    let engine = EngineHandle::open(&db_path).unwrap();
    engine.index_directory(&root, false).unwrap();

    let mut core = HostCore::new(
        engine.clone(),
        AppCatalog::default(),
        WinSettings::default(),
        settings_path.clone(),
        Box::new(NoopDialogAdapter),
        false,
        "en-US".to_string(),
    );

    // Disable file indexing via UiToHost.
    let eff = core.handle_ui_message(UiToHost::SetFileIndexingEnabled { enabled: false });
    assert!(!core.settings().file_indexing_enabled);
    assert!(!core.engine().file_indexing_enabled());
    assert!(!core.engine().has_loaded_session());
    assert!(eff.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(snap))
            if !snap.file_indexing_enabled
    )));
    assert!(eff.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::StateUpdate { index_status, .. })
            if !index_status.file_indexing_enabled && index_status.message.is_none()
    )));
    let persisted = WinSettings::load(&settings_path).expect("reload persisted settings");
    assert!(!persisted.file_indexing_enabled);

    // Calculator still works normally and search diagnostic emits zero error banners.
    let calc_eff = core.handle_ui_message(UiToHost::QueryChanged {
        query: "2 + 2".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 1,
    });
    assert!(calc_eff.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::ResultsUpdate { results, search_diagnostic, .. })
            if results.iter().any(|r| r.title.contains('4')) && search_diagnostic.is_none()
    )));
    assert!(
        crate::search::diagnose_search_state(
            "roadmap_notes",
            None,
            &core.engine().cached_status(),
            false,
            false,
        )
        .is_none(),
        "disabled file indexing must never emit scope/not-ready diagnostic banner"
    );

    // Re-enable -> session reloads and file search resumes.
    let reenable_eff = core.handle_ui_message(UiToHost::SetFileIndexingEnabled { enabled: true });
    assert!(core.settings().file_indexing_enabled);
    assert!(core.engine().file_indexing_enabled());
    assert!(core.engine().has_loaded_session());
    assert!(reenable_eff.iter().any(|e| matches!(
        e,
        HostEffect::SendToSettings(HostToUi::SettingsSnapshot(snap))
            if snap.file_indexing_enabled
    )));
    assert!(
        !core
            .engine()
            .search("roadmap_notes", lumen::Mode::Name, 10)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn agent_workflow_parity_search_drop_and_attached_files_handoff() {
    let root = std::env::temp_dir().join(format!("lumen-win-agent-parity-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();

    let mut core = make_host_core(&root);

    // 1. AskAgentWithFiles populates AgentInitState.attached_files on AgentWindowReady.
    let _ = core.handle_ui_message(UiToHost::AskAgentWithFiles {
        paths: vec![
            r"C:\Docs\architecture.md".to_string(),
            r"c:\docs\architecture.md".to_string(),
            r"C:\Docs\metrics.csv".to_string(),
        ],
        prompt: None,
    });
    let ready_effs = core.handle_ui_message(UiToHost::AgentWindowReady);
    assert!(ready_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToAgent(HostToUi::AgentInitState {
            attached_files,
            ..
        }) if attached_files.len() == 2
            && attached_files[0] == r"C:\Docs\architecture.md"
            && attached_files[1] == r"C:\Docs\metrics.csv"
    )));

    let next = core.take_agent_init_state();
    assert!(matches!(next, HostToUi::AgentInitState {
        attached_files, draft_prompt: None, ..
    } if attached_files.is_empty()));

    // 2. Validate again on submission. A file can disappear after it was dropped.
    let file = root.join("architecture.md");
    fs::write(&file, "Architecture").unwrap();
    let start = UiToHost::AgentStartRun {
        request_id: 73,
        session_id: Some("sess-1".to_string()),
        prompt: "Compare files".to_string(),
        workspace_dir: Some(root.to_string_lossy().into_owned()),
        active_skill: None,
        attached_files: vec![file.display().to_string()],
    };
    let start_effs = core.handle_ui_message(start.clone());
    assert!(start_effs.iter().any(|e| matches!(
        e,
        HostEffect::StartAgentWorkspaceRun {
            request_id: 73,
            attached_files,
            ..
        } if attached_files == &vec![file.display().to_string()]
    )));
    fs::remove_file(&file).unwrap();
    assert!(matches!(core.handle_ui_message(start).as_slice(),
        [HostEffect::SendToAgent(HostToUi::AgentEvent { request_id: Some(73), event_json })]
            if event_json.contains("attachment_unavailable")));
    assert!(matches!(
        core.handle_ui_message(UiToHost::AskAgentWithFiles {
            paths: vec![file.display().to_string()],
            prompt: Some("Summarize".to_owned()),
        })
        .as_slice(),
        [HostEffect::SendToUi(HostToUi::Toast { .. })]
    ));

    // 3. AgentSearchFiles returns empty hits for blank query and caps limit to 6.
    let empty_search = core.handle_ui_message(UiToHost::AgentSearchFiles {
        request_id: 7,
        query: "   ".to_string(),
        limit: Some(12),
    });
    assert!(empty_search.iter().any(|e| matches!(
        e,
        HostEffect::SendToAgent(HostToUi::AgentSearchFilesResult {
            request_id: 7,
            query,
            hits,
        }) if query.is_empty() && hits.is_empty()
    )));

    let corpus = root.join("corpus");
    fs::create_dir_all(&corpus).unwrap();
    for i in 0..8 {
        fs::write(corpus.join(format!("report-{i}.md")), "body").unwrap();
    }
    core.engine().index_directory(&corpus, false).unwrap();
    core.engine().reload().unwrap();
    let effects = core.handle_ui_message(UiToHost::AgentSearchFiles {
        request_id: 8,
        query: " report ".to_owned(),
        limit: Some(30),
    });
    let [HostEffect::SearchAgentFiles(job)] = effects.as_slice() else {
        panic!("nonempty mentions must be scheduled off the UI thread")
    };
    assert!(
        matches!(job.clone().run(core.engine()), HostToUi::AgentSearchFilesResult {
        request_id: 8, query, hits,
    } if query == "report" && hits.len() == 6 && hits.iter().all(|h| h.name.starts_with("report-")))
    );

    // 4. AgentDropFiles validates resident files and rejects UNC / missing paths.
    let local_file = root.join("release-notes.md");
    std::fs::write(&local_file, b"# Release Notes").unwrap();
    let drop_effs = core.handle_ui_message(UiToHost::AgentDropFiles {
        draft_id: 12,
        paths: vec![
            local_file.to_string_lossy().into_owned(),
            local_file.to_string_lossy().to_ascii_uppercase(),
            r"\\server\share\remote.pdf".to_string(),
            root.join("missing.txt").to_string_lossy().into_owned(),
        ],
    });
    assert!(drop_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToAgent(HostToUi::AgentDroppedFiles {
            draft_id: 12,
            accepted,
            rejected,
        }) if accepted.len() == 1
            && accepted[0] == local_file.to_string_lossy()
            && rejected.iter().any(|r| r.reason == "network_path")
            && rejected.iter().any(|r| r.reason == "invalid")
    )));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn should_hide_on_inactive_boundary_matrix_and_explicit_close() {
    use std::time::{Duration, Instant};

    let shown = Instant::now();
    let base = InactiveHideInput {
        acquiring_foreground: false,
        last_shown_at: Some(shown),
        now: shown + Duration::from_millis(50),
        other_is_null: false,
        other_is_family: false,
        fg_is_family: false,
        pointer_button_down: false,
        ime_composing: false,
        returning_to_history: false,
        dragging_panel: false,
        dragging_file: false,
    };

    // 1. Re-entrant WA_INACTIVE while acquiring foreground must NEVER hide, even past grace or on click/null.
    for delta_ms in [0, 50, INACTIVE_HIDE_GRACE_MS, 500] {
        for (other_is_null, pointer_button_down) in
            [(false, false), (true, false), (false, true), (true, true)]
        {
            assert!(
                !should_hide_on_inactive(InactiveHideInput {
                    acquiring_foreground: true,
                    now: shown + Duration::from_millis(delta_ms),
                    other_is_null,
                    pointer_button_down,
                    ..base
                }),
                "must not hide while acquiring_foreground (delta={delta_ms}, null={other_is_null}, ptr={pointer_button_down})"
            );
        }
    }

    // 2. Within 180ms grace window, non-click / null-other / family-fg transitions must NOT hide.
    for delta_ms in [0, 10, 50, INACTIVE_HIDE_GRACE_MS - 1] {
        let now = shown + Duration::from_millis(delta_ms);
        assert!(!should_hide_on_inactive(InactiveHideInput {
            now,
            other_is_null: true,
            pointer_button_down: false,
            ..base
        }));
        assert!(!should_hide_on_inactive(InactiveHideInput {
            now,
            other_is_null: true,
            pointer_button_down: true,
            ..base
        }));
        assert!(!should_hide_on_inactive(InactiveHideInput {
            now,
            fg_is_family: true,
            pointer_button_down: true,
            ..base
        }));
        assert!(!should_hide_on_inactive(InactiveHideInput {
            now,
            other_is_null: false,
            fg_is_family: false,
            pointer_button_down: false,
            ..base
        }));
        // Explicit click onto an external window inside grace window dismisses immediately.
        assert!(should_hide_on_inactive(InactiveHideInput {
            now,
            other_is_null: false,
            fg_is_family: false,
            pointer_button_down: true,
            ..base
        }));
    }

    // 3. At/after grace boundary (180ms+), external WA_INACTIVE hides normally.
    for delta_ms in [INACTIVE_HIDE_GRACE_MS, INACTIVE_HIDE_GRACE_MS + 20, 1_000] {
        let now = shown + Duration::from_millis(delta_ms);
        assert!(should_hide_on_inactive(InactiveHideInput { now, ..base }));
        assert!(should_hide_on_inactive(InactiveHideInput {
            now,
            other_is_null: true,
            ..base
        }));
    }

    // 4. Without last_shown_at, external WA_INACTIVE hides normally.
    assert!(should_hide_on_inactive(InactiveHideInput {
        last_shown_at: None,
        ..base
    }));

    // 5. Existing guards (IME, history return, drag, family target) always suppress auto-hide.
    let after_grace = shown + Duration::from_millis(INACTIVE_HIDE_GRACE_MS + 200);
    assert!(!should_hide_on_inactive(InactiveHideInput {
        now: after_grace,
        ime_composing: true,
        ..base
    }));
    assert!(!should_hide_on_inactive(InactiveHideInput {
        now: after_grace,
        returning_to_history: true,
        ..base
    }));
    assert!(!should_hide_on_inactive(InactiveHideInput {
        now: after_grace,
        dragging_panel: true,
        ..base
    }));
    assert!(!should_hide_on_inactive(InactiveHideInput {
        now: after_grace,
        dragging_file: true,
        ..base
    }));
    assert!(!should_hide_on_inactive(InactiveHideInput {
        now: after_grace,
        other_is_family: true,
        ..base
    }));

    // 6. Explicit ClosePanel always emits HidePanel regardless of grace window.
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);
    let close_effects = core.handle_ui_message(UiToHost::ClosePanel);
    assert!(
        close_effects
            .iter()
            .any(|e| matches!(e, HostEffect::HidePanel))
    );
}

#[test]
fn right_click_fill_active_dialog_open_save_and_dismissed_fallback() {
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Default)]
    struct RecordedDialogOps {
        active: Option<DialogContext>,
        visible: Option<DialogContext>,
        foreground_hwnd: isize,
        filename: String,
        navigated_folders: Vec<PathBuf>,
        committed_files: Vec<PathBuf>,
    }

    struct RecordingDialogAdapter {
        ops: Rc<RefCell<RecordedDialogOps>>,
    }

    impl DialogAdapter for RecordingDialogAdapter {
        fn active_dialog(&self) -> Option<DialogContext> {
            self.ops.borrow().active.clone()
        }

        fn visible_file_dialog(&self) -> Option<DialogContext> {
            self.ops.borrow().visible.clone()
        }

        fn is_foreground(&self, dialog: &DialogContext) -> bool {
            self.ops.borrow().foreground_hwnd == dialog.hwnd
        }

        fn read_filename(&self, _dialog: &DialogContext) -> Option<String> {
            Some(self.ops.borrow().filename.clone())
        }

        fn navigate_folder(
            &self,
            dialog: &DialogContext,
            folder: &Path,
        ) -> anyhow::Result<SwitchOutcome> {
            let mut ops = self.ops.borrow_mut();
            if ops.foreground_hwnd != dialog.hwnd {
                return Ok(SwitchOutcome::AbortedFocusLost);
            }
            ops.navigated_folders.push(folder.to_path_buf());
            Ok(match dialog.kind {
                DialogKind::Save => SwitchOutcome::SwitchedDirectoryPreservingName,
                DialogKind::Open => SwitchOutcome::SwitchedFolder,
            })
        }

        fn commit_file_selection(
            &self,
            dialog: &DialogContext,
            file: &Path,
        ) -> anyhow::Result<SwitchOutcome> {
            let mut ops = self.ops.borrow_mut();
            if ops.foreground_hwnd != dialog.hwnd {
                return Ok(SwitchOutcome::AbortedFocusLost);
            }
            ops.committed_files.push(file.to_path_buf());
            Ok(SwitchOutcome::SelectedFile)
        }

        fn switch_folder(
            &self,
            dialog: &DialogContext,
            folder: &Path,
        ) -> anyhow::Result<SwitchOutcome> {
            self.navigate_folder(dialog, folder)
        }

        fn select_file(
            &self,
            dialog: &DialogContext,
            file: &Path,
        ) -> anyhow::Result<SwitchOutcome> {
            self.commit_file_selection(dialog, file)
        }
    }

    let temp = create_smoke_temp_dir().unwrap();
    let sample_dir = temp.0.join("docs");
    fs::create_dir_all(&sample_dir).unwrap();
    let sample_file = sample_dir.join("proposal.pdf");
    fs::write(&sample_file, b"%PDF-1.4").unwrap();
    let sample_file_str = sample_file.to_string_lossy().into_owned();

    let make_file_row = |path: &str| ResultRow {
        id: format!("file:{path}"),
        title: "proposal.pdf".to_string(),
        subtitle: sample_dir.to_string_lossy().into_owned(),
        path: Some(path.to_string()),
        kind: ResultKind::File,
        availability: None,
        category_badge: Some("PDF".to_string()),
        icon_data_uri: None,
        symbol: None,
        snippet: None,
        pdf_page: None,
        has_preview: true,
        highlight_ranges: Vec::new(),
        mtime: None,
        size_bytes: None,
    };

    // 1. Open dialog + file: fill_active_dialog is index 0 with Enter, Enter removed from open,
    //    and executing fill_active_dialog emits ExecuteQuickSwitch (not PerformShellAction "open")
    //    and calls commit_file_selection.
    let open_dialog = DialogContext {
        hwnd: 8101,
        process_id: 501,
        app_name: "Chrome".to_string(),
        kind: DialogKind::Open,
    };
    let fallback_dialog = DialogContext {
        hwnd: 8103,
        process_id: 503,
        app_name: "Firefox".to_string(),
        kind: DialogKind::Open,
    };
    let open_ops = Rc::new(RefCell::new(RecordedDialogOps {
        active: Some(open_dialog.clone()),
        visible: Some(fallback_dialog.clone()),
        foreground_hwnd: open_dialog.hwnd,
        filename: String::new(),
        ..Default::default()
    }));
    let db_path = temp.0.join("qs-open.db");
    let settings_path = temp.0.join("qs-open-settings.json");
    let engine = EngineHandle::open(&db_path).unwrap();
    let mut core = HostCore::new(
        engine,
        AppCatalog::default(),
        WinSettings {
            locale: Some("en".to_string()),
            ..WinSettings::default()
        },
        settings_path,
        Box::new(RecordingDialogAdapter {
            ops: Rc::clone(&open_ops),
        }),
        false,
        "en-US".to_string(),
    );
    let _ = core.prepare_for_show_with_context(open_dialog.hwnd, None);
    core.results = vec![make_file_row(&sample_file_str)];
    core.selected_index = 0;

    let menu_effs = core.open_context_menu_for_index(0);
    let items = menu_effs
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items }) => {
                Some(items.clone())
            }
            _ => None,
        })
        .expect("context menu should open");
    assert_eq!(items[0].id, "fill_active_dialog");
    assert_eq!(items[0].label, "Fill into Chrome Dialog");
    assert_eq!(items[0].shortcut.as_deref(), Some("Enter"));
    let open_item = items.iter().find(|i| i.id == "open").expect("open action");
    assert_eq!(open_item.shortcut, None);

    let run_effs = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "fill_active_dialog".to_string(),
        path: sample_file_str.clone(),
    });
    assert!(!run_effs.iter().any(|e| matches!(
        e,
        HostEffect::PerformShellAction { action_id, .. } if action_id == "open"
    )));
    let (eff_dialog, eff_path, eff_is_dir) = run_effs
        .iter()
        .find_map(|e| match e {
            HostEffect::ExecuteQuickSwitch {
                dialog,
                path,
                is_dir,
            } => Some((dialog.clone(), path.clone(), *is_dir)),
            _ => None,
        })
        .expect("must emit ExecuteQuickSwitch");
    assert_eq!(eff_dialog, open_dialog);
    assert_eq!(eff_path, sample_file);
    assert!(!eff_is_dir);

    let adapter = RecordingDialogAdapter {
        ops: Rc::clone(&open_ops),
    };
    let outcome =
        crate::quick_switch::execute_quick_switch(&adapter, &eff_dialog, &eff_path, eff_is_dir)
            .unwrap();
    assert_eq!(outcome, SwitchOutcome::SelectedFile);
    assert_eq!(open_ops.borrow().committed_files, vec![sample_file.clone()]);

    // 2. Save dialog + file: label is parent-folder preserve-name; executing navigates parent dir
    //    only, preserves filename, and never calls commit_file_selection.
    let save_dialog = DialogContext {
        hwnd: 8102,
        process_id: 502,
        app_name: "Word".to_string(),
        kind: DialogKind::Save,
    };
    let save_ops = Rc::new(RefCell::new(RecordedDialogOps {
        active: Some(save_dialog.clone()),
        visible: Some(save_dialog.clone()),
        foreground_hwnd: save_dialog.hwnd,
        filename: "draft-v2.docx".to_string(),
        ..Default::default()
    }));
    let db_path2 = temp.0.join("qs-save.db");
    let settings_path2 = temp.0.join("qs-save-settings.json");
    let engine2 = EngineHandle::open(&db_path2).unwrap();
    let mut save_core = HostCore::new(
        engine2,
        AppCatalog::default(),
        WinSettings {
            locale: Some("en".to_string()),
            ..WinSettings::default()
        },
        settings_path2,
        Box::new(RecordingDialogAdapter {
            ops: Rc::clone(&save_ops),
        }),
        false,
        "en-US".to_string(),
    );
    let _ = save_core.prepare_for_show_with_context(save_dialog.hwnd, None);
    save_core.results = vec![make_file_row(&sample_file_str)];
    save_core.selected_index = 0;

    let save_menu_effs = save_core.open_context_menu_for_index(0);
    let save_items = save_menu_effs
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items }) => {
                Some(items.clone())
            }
            _ => None,
        })
        .expect("save context menu should open");
    assert_eq!(save_items[0].id, "fill_active_dialog");
    assert_eq!(
        save_items[0].label,
        "Switch Word to Parent Folder (Keep Name)"
    );
    assert_eq!(save_items[0].shortcut.as_deref(), Some("Enter"));

    let save_run_effs = save_core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "fill_active_dialog".to_string(),
        path: sample_file_str.clone(),
    });
    let (s_dialog, s_path, s_is_dir) = save_run_effs
        .iter()
        .find_map(|e| match e {
            HostEffect::ExecuteQuickSwitch {
                dialog,
                path,
                is_dir,
            } => Some((dialog.clone(), path.clone(), *is_dir)),
            _ => None,
        })
        .expect("save fill_active_dialog must emit ExecuteQuickSwitch");
    let save_adapter = RecordingDialogAdapter {
        ops: Rc::clone(&save_ops),
    };
    let save_outcome =
        crate::quick_switch::execute_quick_switch(&save_adapter, &s_dialog, &s_path, s_is_dir)
            .unwrap();
    assert_eq!(save_outcome, SwitchOutcome::SwitchedDirectoryPreservingName);
    assert_eq!(
        save_ops.borrow().navigated_folders,
        vec![sample_dir.clone()]
    );
    assert_eq!(save_ops.borrow().filename, "draft-v2.docx");
    assert!(save_ops.borrow().committed_files.is_empty());

    // 3. Dismissed banner / non-foreground fallback: visible_file_dialog() populates
    //    fill_active_dialog with shortcut: None (preserving Enter on open) and executes cleanly;
    //    when no dialog exists, emits localized error toast and execute_quick_switch aborts.
    let editor_hwnd = 9001;
    let fallback_ops = Rc::new(RefCell::new(RecordedDialogOps {
        active: None,
        visible: Some(fallback_dialog.clone()),
        foreground_hwnd: editor_hwnd,
        ..Default::default()
    }));
    let db_path3 = temp.0.join("qs-fallback.db");
    let settings_path3 = temp.0.join("qs-fallback-settings.json");
    let engine3 = EngineHandle::open(&db_path3).unwrap();
    let mut fb_core = HostCore::new(
        engine3,
        AppCatalog::default(),
        WinSettings {
            locale: Some("en".to_string()),
            ..WinSettings::default()
        },
        settings_path3,
        Box::new(RecordingDialogAdapter {
            ops: Rc::clone(&fallback_ops),
        }),
        false,
        "en-US".to_string(),
    );
    // A text editor was foreground at wake. A browser's visible Open dialog
    // can be chosen explicitly, but must never take over normal activation.
    let _ = fb_core.prepare_for_show_with_context(editor_hwnd, None);
    fb_core.results = vec![make_file_row(&sample_file_str)];
    let activate = fb_core.handle_ui_message(UiToHost::Activate {
        index: 0,
        alternate: false,
        expected_id: None,
        results_gen: None,
    });
    assert!(activate.iter().any(|e| matches!(e,
        HostEffect::PerformShellAction { action_id, path } if action_id == "open" && path == &sample_file_str
    )));
    assert!(
        !activate
            .iter()
            .any(|e| matches!(e, HostEffect::ExecuteQuickSwitch { .. }))
    );

    let _ = fb_core.prepare_for_show_with_context(editor_hwnd, None);
    assert!(fb_core.file_dialog_banner().is_none());
    fb_core.results = vec![make_file_row(&sample_file_str)];
    let _ = fb_core.handle_ui_message(UiToHost::ToggleContextMenu);
    let fill = &fb_core.context_items[0];
    assert_eq!(fill.id, "fill_active_dialog");
    assert_eq!(fill.label, "Fill into Firefox Dialog");
    assert_eq!(fill.shortcut, None);
    assert!(
        fb_core
            .context_items
            .iter()
            .any(|item| item.id == "open" && item.shortcut.as_deref() == Some("Enter"))
    );
    // A change in Z-order must not replace the Firefox target shown to the user.
    fallback_ops.borrow_mut().visible = Some(save_dialog.clone());
    let explicit = fb_core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "fill_active_dialog".to_string(),
        path: sample_file_str.clone(),
    });
    assert!(explicit.iter().any(|e| matches!(e,
        HostEffect::ExecuteQuickSwitch { dialog, path, .. } if dialog == &fallback_dialog && path == &sample_file
    )));

    // A delayed duplicate after the menu closed must not select a newly visible target.
    let late = fb_core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "fill_active_dialog".to_string(),
        path: sample_file_str.clone(),
    });
    assert!(
        !late
            .iter()
            .any(|e| matches!(e, HostEffect::ExecuteQuickSwitch { .. }))
    );

    // A dismissed foreground banner still allows explicit right-click fill.
    fallback_ops.borrow_mut().visible = Some(fallback_dialog.clone());
    fallback_ops.borrow_mut().foreground_hwnd = fallback_dialog.hwnd;
    fallback_ops.borrow_mut().active = Some(fallback_dialog.clone());
    let _ = fb_core.prepare_for_show_with_context(fallback_dialog.hwnd, None);
    assert_eq!(fb_core.active_dialog, Some(fallback_dialog.clone()));
    let _ = fb_core.handle_ui_message(UiToHost::QuickSwitchDismiss);
    assert!(fb_core.active_dialog.is_none());

    fb_core.results = vec![make_file_row(&sample_file_str)];
    fb_core.selected_index = 0;
    let fb_menu_effs = fb_core.handle_ui_message(UiToHost::OpenContextMenuAt {
        index: 0,
        expected_id: None,
        results_gen: None,
    });
    let fb_items = fb_menu_effs
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items }) => {
                Some(items.clone())
            }
            _ => None,
        })
        .expect("fallback context menu should open");
    assert_eq!(fb_items[0].id, "fill_active_dialog");
    assert_eq!(fb_items[0].shortcut, None);
    assert_eq!(
        fb_items
            .iter()
            .find(|i| i.id == "open")
            .and_then(|i| i.shortcut.as_deref()),
        Some("Enter")
    );

    let fb_run_effs = fb_core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "fill_active_dialog".to_string(),
        path: sample_file_str.clone(),
    });
    assert!(fb_run_effs.iter().any(|e| matches!(
        e,
        HostEffect::ExecuteQuickSwitch { dialog, .. } if dialog == &fallback_dialog
    )));

    // Missing / focus-lost dialog: emits localized error toast, and execute_quick_switch returns AbortedFocusLost.
    fallback_ops.borrow_mut().active = None;
    fallback_ops.borrow_mut().visible = None;
    fallback_ops.borrow_mut().foreground_hwnd = 0;
    let _ = fb_core.prepare_for_show_with_context(editor_hwnd, None);
    fb_core.results = vec![make_file_row(&sample_file_str)];
    let _ = fb_core.handle_ui_message(UiToHost::ToggleContextMenu);
    assert_eq!(fb_core.context_items[0].id, "open");
    assert!(
        !fb_core
            .context_items
            .iter()
            .any(|item| item.id == "fill_active_dialog")
    );
    let missing_effs = fb_core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "fill_active_dialog".to_string(),
        path: sample_file_str,
    });
    assert!(missing_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast { message, is_error: true })
            if message == crate::i18n::t("en", "quick_switch.error_dialog_lost")
    )));
    let lost_adapter = RecordingDialogAdapter {
        ops: Rc::clone(&fallback_ops),
    };
    let lost_outcome = crate::quick_switch::execute_quick_switch(
        &lost_adapter,
        &fallback_dialog,
        &sample_file,
        false,
    )
    .unwrap();
    assert_eq!(lost_outcome, SwitchOutcome::AbortedFocusLost);
}

#[test]
fn progressive_image_search_pagination_advances_tiers_preserves_scroll_and_resets_on_query_change()
{
    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);

    let make_image_rows = |count: usize| -> Vec<ResultRow> {
        (0..count)
            .map(|idx| ResultRow {
                id: format!("img:{idx}"),
                title: format!("photo_{idx:03}.jpg"),
                subtitle: temp.0.display().to_string(),
                path: Some(
                    temp.0
                        .join(format!("photo_{idx:03}.jpg"))
                        .display()
                        .to_string(),
                ),
                kind: ResultKind::File,
                availability: Some("local".to_string()),
                category_badge: Some("IMG".to_string()),
                icon_data_uri: None,
                symbol: Some("image".to_string()),
                snippet: None,
                pdf_page: None,
                has_preview: true,
                highlight_ranges: Vec::new(),
                mtime: None,
                size_bytes: None,
            })
            .collect()
    };

    assert_eq!(core.image_search_limit(), 48);
    assert!(!core.is_image_search_loading_more());
    assert!(!core.has_more_images());

    // Non-image query ignores LoadMoreImages completely.
    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: "budget".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 1,
    });
    assert!(
        core.handle_ui_message(UiToHost::LoadMoreImages { query: None })
            .is_empty()
    );
    assert_eq!(core.image_search_limit(), 48);

    // 1. Initial `img sunset` query starts at tier 48 with has_more_images = false, preserve_scroll = false.
    let q_effs = core.handle_ui_message(UiToHost::QueryChanged {
        query: "img sunset".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 2,
    });
    assert_eq!(core.image_search_limit(), 48);
    let gen_48 = q_effs
        .iter()
        .find_map(|e| match e {
            HostEffect::ScheduleAsyncSearch { generation, .. } => Some(*generation),
            _ => None,
        })
        .expect("img query should schedule Lane 2 search");
    assert!(q_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::ResultsUpdate {
            has_more_images: false,
            preserve_scroll: false,
            ..
        })
    )));

    // Lane 2 returns 48 image rows -> has_more_images = true, preserve_scroll = false.
    let ready_48 = core.handle_search_worker_event(SearchWorkerEvent::ResultsReady {
        generation: gen_48,
        rows: make_image_rows(48),
        diagnostic: None,
    });
    assert!(core.has_more_images());
    assert!(!core.is_image_search_loading_more());
    assert!(ready_48.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::ResultsUpdate {
            results,
            has_more_images: true,
            preserve_scroll: false,
            ..
        }) if results.len() == 48
    )));

    // Move selection to row 43 near the bottom before loading more.
    core.selected_index = 43;

    // Stale query on LoadMoreImages is safely ignored.
    assert!(
        core.handle_ui_message(UiToHost::LoadMoreImages {
            query: Some("img mountains".to_string()),
        })
        .is_empty()
    );
    assert_eq!(core.image_search_limit(), 48);

    // 2. Progressive expansion 48 -> 96 -> 160 -> 240 preserves visible rows while loading,
    // preserves selected_index, and emits preserve_scroll = true on arrival.
    for &(expected_next, expected_has_more) in &[(96usize, true), (160, true), (240, false)] {
        let prev_visible_len = core.results.len();
        let load_effs = core.handle_ui_message(UiToHost::LoadMoreImages {
            query: Some("img sunset".to_string()),
        });
        assert_eq!(core.image_search_limit(), expected_next);
        assert!(core.is_image_search_loading_more());
        assert_eq!(
            core.results.len(),
            prev_visible_len,
            "visible rows must not clear while fetching expanded tier"
        );
        assert_eq!(core.selected_index, 43);
        assert!(
            !load_effs
                .iter()
                .any(|e| matches!(e, HostEffect::SendToUi(_))),
            "LoadMoreImages must not flash intermediate UI state before ResultsReady"
        );
        let next_gen = load_effs
            .iter()
            .find_map(|e| match e {
                HostEffect::ScheduleAsyncSearch { generation, .. } => Some(*generation),
                _ => None,
            })
            .expect("LoadMoreImages should schedule Lane 2 search");

        // Duplicate LoadMoreImages while already loading must be deduplicated.
        assert!(
            core.handle_ui_message(UiToHost::LoadMoreImages {
                query: Some("img sunset".to_string()),
            })
            .is_empty()
        );
        assert_eq!(core.image_search_limit(), expected_next);

        let ready_effs = core.handle_search_worker_event(SearchWorkerEvent::ResultsReady {
            generation: next_gen,
            rows: make_image_rows(expected_next),
            diagnostic: None,
        });
        assert!(!core.is_image_search_loading_more());
        assert_eq!(core.has_more_images(), expected_has_more);
        assert_eq!(core.selected_index, 43);
        assert!(ready_effs.iter().any(|e| matches!(
            e,
            HostEffect::SendToUi(HostToUi::ResultsUpdate {
                results,
                selected_index: 43,
                has_more_images,
                preserve_scroll: true,
                ..
            }) if results.len() == expected_next && *has_more_images == expected_has_more
        )));
    }

    // Terminal 240 cap reached: further LoadMoreImages is a no-op.
    assert!(
        core.handle_ui_message(UiToHost::LoadMoreImages {
            query: Some("img sunset".to_string()),
        })
        .is_empty()
    );
    assert_eq!(core.image_search_limit(), 240);

    // 3. Changing query (including CJK `图` command) resets limit back to 48 and clears flags.
    let zh_effs = core.handle_ui_message(UiToHost::QueryChanged {
        query: "图 晚霞".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 3,
    });
    assert_eq!(core.image_search_limit(), 48);
    assert!(!core.is_image_search_loading_more());
    assert!(!core.has_more_images());
    let zh_gen = zh_effs
        .iter()
        .find_map(|e| match e {
            HostEffect::ScheduleAsyncSearch { generation, .. } => Some(*generation),
            _ => None,
        })
        .expect("CJK `图` query should schedule Lane 2 search");

    // Partial result count (< 48) marks has_more_images = false.
    let partial_effs = core.handle_search_worker_event(SearchWorkerEvent::ResultsReady {
        generation: zh_gen,
        rows: make_image_rows(19),
        diagnostic: None,
    });
    assert!(!core.has_more_images());
    assert!(partial_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::ResultsUpdate {
            results,
            has_more_images: false,
            preserve_scroll: false,
            ..
        }) if results.len() == 19
    )));

    // 4. ClosePanel reset also resets limit back to 48.
    let _ = core.handle_ui_message(UiToHost::LoadMoreImages { query: None });
    assert_eq!(core.image_search_limit(), 96);
    let _ = core.handle_ui_message(UiToHost::ClosePanel);
    assert_eq!(core.image_search_limit(), 48);
    assert!(!core.is_image_search_loading_more());
    assert!(!core.has_more_images());
}

#[test]
fn rc2_host_core_tiling_hotkeys_browser_tabs_clipboard_ocr_ttl_and_quick_tour() {
    use crate::browser_tabs::PlatformBrowserTab;
    use crate::clipboard::encode_png_rgba;
    use lumen_domain::browser_tabs::BrowserTab;
    use lumen_domain::window_layout::TilingHotkeyAction;

    let temp = create_smoke_temp_dir().unwrap();
    let dir = &temp.0;
    let mut core = make_host_core(dir);

    // 1. Default SettingsSnapshot has all 6 optional tiling hotkeys OFF (sparse empty map), 90s TTL, and browser_tabs_blend_enabled = true.
    let snap0 = core.settings_snapshot();
    assert!(snap0.tiling_hotkey_statuses.is_empty());
    assert_eq!(snap0.clipboard_sensitive_ttl_secs, 90);
    assert!(snap0.browser_tabs_blend_enabled);

    // 2. SetTilingHotKey rejects collision with main hotkey (Alt+Space) and accepts a clean shortcut.
    let collide_eff = core.handle_ui_message(UiToHost::SetTilingHotKey {
        action: "swap".to_string(),
        shortcut: Some("Alt+Space".to_string()),
    });
    assert_eq!(
        core.settings().tiling_hotkeys.get(TilingHotkeyAction::Swap),
        None
    );
    assert!(collide_eff.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
            | HostEffect::SendToSettings(HostToUi::Toast { is_error: true, .. })
    )));

    let bind_eff = core.handle_ui_message(UiToHost::SetTilingHotKey {
        action: "swap".to_string(),
        shortcut: Some("Ctrl+Alt+S".to_string()),
    });
    assert!(
        core.settings()
            .tiling_hotkeys
            .get(TilingHotkeyAction::Swap)
            .is_some()
    );
    assert!(bind_eff.iter().any(|e| matches!(
        e,
        HostEffect::RebindTilingHotKey {
            action: TilingHotkeyAction::Swap,
            config: Some(_)
        }
    )));

    let clear_eff = core.handle_ui_message(UiToHost::SetTilingHotKey {
        action: "swap".to_string(),
        shortcut: None,
    });
    assert_eq!(
        core.settings().tiling_hotkeys.get(TilingHotkeyAction::Swap),
        None
    );
    assert!(clear_eff.iter().any(|e| matches!(
        e,
        HostEffect::RebindTilingHotKey {
            action: TilingHotkeyAction::Swap,
            config: None
        }
    )));

    // 3. SetClipboardSensitiveTtl, SetBrowserTabsBlendEnabled, and OpenQuickTour wire cleanly.
    let _ = core.handle_ui_message(UiToHost::SetClipboardSensitiveTtl { ttl_secs: 60 });
    assert_eq!(core.settings().clipboard_sensitive_ttl_secs, 60);
    let _ = core.handle_ui_message(UiToHost::SetBrowserTabsBlendEnabled { enabled: false });
    assert!(!core.settings().browser_tabs_blend_enabled);

    let tour_eff = core.handle_ui_message(UiToHost::OpenQuickTour);
    assert!(tour_eff.iter().any(|e| matches!(e, HostEffect::ShowPanel)));
    assert!(
        tour_eff
            .iter()
            .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::ShowQuickTour)))
    );
    assert_eq!(core.current_logical_size(), (840, 560));

    let dismiss_tour_eff = core.handle_ui_message(UiToHost::DismissCard);
    assert!(!core.quick_tour_open);
    assert!(
        dismiss_tour_eff
            .iter()
            .any(|e| matches!(e, HostEffect::ResizePanel))
    );
    assert_eq!(core.current_logical_size().0, 680);
    assert!(core.current_logical_size().1 < 560);

    // 4. Clipboard offline OCR action dispatches RunClipboardOcr and handles success/empty/error.
    let png = encode_png_rgba(2, 2, &[120; 16]).unwrap();
    let clip_img = core
        .clipboard
        .record_image(&png, None, Some("SnippingTool".into()), 50_000)
        .unwrap();
    let ocr_eff = core.handle_ui_message(UiToHost::ClipboardAction {
        action: "ocr".to_string(),
        id: Some(clip_img.id.clone()),
    });
    assert!(ocr_eff.iter().any(|e| matches!(
        e,
        HostEffect::RunClipboardOcr { clip_id, image_path }
            if clip_id == &clip_img.id && image_path.exists()
    )));

    let ok_ocr =
        core.handle_clipboard_ocr_completed(&clip_img.id, Ok("Invoice #4096".to_string()), false);
    assert!(ok_ocr.iter().any(|e| matches!(
        e,
        HostEffect::CopyText {
            text,
            toast_message: Some(_)
        } if text == "Invoice #4096"
    )));
    assert_eq!(
        core.clipboard
            .get_item(&clip_img.id)
            .and_then(|item| item.ocr_text.as_deref()),
        Some("Invoice #4096")
    );

    let empty_ocr =
        core.handle_clipboard_ocr_completed(&clip_img.id, Ok("   \n ".to_string()), false);
    assert!(
        !empty_ocr
            .iter()
            .any(|e| matches!(e, HostEffect::CopyText { .. }))
    );
    assert!(empty_ocr.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast {
            is_error: false,
            ..
        })
    )));

    let failed_ocr = core.handle_clipboard_ocr_completed(
        &clip_img.id,
        Err("ocr engine unavailable".to_string()),
        false,
    );
    assert!(failed_ocr.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::Toast { is_error: true, .. })
    )));

    // 5. BrowserTab row activation and Ctrl+K context actions dispatch cleanly.
    let tab = PlatformBrowserTab {
        tab: BrowserTab {
            browser: "Microsoft Edge".to_string(),
            window_index: 1,
            tab_index: 1,
            title: "Rust Release Notes".to_string(),
            url: "https://blog.rust-lang.org/".to_string(),
            active: false,
        },
        hwnd: 42,
    };
    let row_id = tab.row_id();
    core.browser_tabs
        .store_snapshot(vec![tab], crate::clipboard::current_unix_ms());
    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: "tab rust".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 1,
    });
    assert_eq!(core.results.len(), 1);
    assert_eq!(core.results[0].kind, ResultKind::BrowserTab);

    let md_eff = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "tab_copy_markdown".to_string(),
        path: "https://blog.rust-lang.org/".to_string(),
    });
    assert!(md_eff.iter().any(|e| matches!(
        e,
        HostEffect::CopyText { text, .. }
            if text == "[Rust Release Notes](https://blog.rust-lang.org/)"
    )));

    let close_eff = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "tab_close".to_string(),
        path: row_id,
    });
    assert!(close_eff.iter().any(|e| matches!(
        e,
        HostEffect::ExecuteBrowserTabAction { action, .. } if action == "close"
    )));
}

#[test]
fn start_file_drag_supports_multi_file_ai_images_and_clipboard_files_and_pngs() {
    let temp = create_smoke_temp_dir().unwrap();
    let root = &temp.0;
    let file_a = root.join("alpha.pdf");
    let file_b = root.join("beta.docx");
    let img_hit = root.join("sunset.jpg");
    let cloud_placeholder = root.join("cloud-stub.pptx");
    std::fs::write(&file_a, b"%PDF-1.4\n").unwrap();
    std::fs::write(&file_b, b"docx").unwrap();
    std::fs::write(&img_hit, b"jpeg").unwrap();
    std::fs::write(&cloud_placeholder, b"stub").unwrap();
    let expected_file_a = crate::drag_drop::validate_draggable_local_file(&file_a).unwrap();
    let expected_file_b = crate::drag_drop::validate_draggable_local_file(&file_b).unwrap();
    let expected_img_hit = crate::drag_drop::validate_draggable_local_file(&img_hit).unwrap();

    let mut core = make_host_core(root);

    // 1. Multi-selected file + `img` AI image search rows filter out cloud placeholders & duplicates.
    core.results = vec![
        ResultRow {
            id: "file:a".to_string(),
            title: "alpha.pdf".to_string(),
            subtitle: root.to_string_lossy().into_owned(),
            path: Some(file_a.to_string_lossy().into_owned()),
            kind: ResultKind::File,
            availability: Some("local".to_string()),
            category_badge: Some("PDF".to_string()),
            icon_data_uri: None,
            symbol: Some("doc".to_string()),
            snippet: None,
            pdf_page: None,
            has_preview: true,
            highlight_ranges: Vec::new(),
            mtime: None,
            size_bytes: None,
        },
        ResultRow {
            id: "img:1".to_string(),
            title: "sunset.jpg".to_string(),
            subtitle: root.to_string_lossy().into_owned(),
            path: Some(img_hit.to_string_lossy().into_owned()),
            kind: ResultKind::File,
            availability: Some("local".to_string()),
            category_badge: Some("IMG".to_string()),
            icon_data_uri: None,
            symbol: Some("image".to_string()),
            snippet: None,
            pdf_page: None,
            has_preview: true,
            highlight_ranges: Vec::new(),
            mtime: None,
            size_bytes: None,
        },
        ResultRow {
            id: "cloud:1".to_string(),
            title: "cloud-stub.pptx".to_string(),
            subtitle: root.to_string_lossy().into_owned(),
            path: Some(cloud_placeholder.to_string_lossy().into_owned()),
            kind: ResultKind::File,
            availability: Some("placeholder".to_string()),
            category_badge: Some("Cloud".to_string()),
            icon_data_uri: None,
            symbol: Some("doc".to_string()),
            snippet: None,
            pdf_page: None,
            has_preview: false,
            highlight_ranges: Vec::new(),
            mtime: None,
            size_bytes: None,
        },
    ];

    // Single `img` AI image search row drag -> StartFileDrag.
    let img_single = core.handle_ui_message(UiToHost::StartFileDrag {
        index: 1,
        expected_id: Some("img:1".to_string()),
        results_gen: None,
        paths: Vec::new(),
    });
    assert!(img_single.iter().any(|e| matches!(
        e,
        HostEffect::StartFileDrag { path } if path == &expected_img_hit
    )));

    // Multi-file drag across file + img + cloud placeholder + UNC + duplicate -> StartFilesDrag with resident files only.
    let multi_eff = core.handle_ui_message(UiToHost::StartFileDrag {
        index: 0,
        expected_id: Some("file:a".to_string()),
        results_gen: None,
        paths: vec![
            cloud_placeholder.to_string_lossy().into_owned(),
            file_a.to_string_lossy().into_owned(),
            file_a.to_string_lossy().into_owned(),
            img_hit.to_string_lossy().into_owned(),
            r"\\server\share\blocked.pdf".to_string(),
        ],
    });
    let dragged_multi = multi_eff
        .iter()
        .find_map(|e| match e {
            HostEffect::StartFilesDrag { paths } => Some(paths.clone()),
            _ => None,
        })
        .expect("multi-file drag must emit HostEffect::StartFilesDrag");
    assert_eq!(
        dragged_multi,
        vec![expected_file_a.clone(), expected_img_hit.clone()]
    );

    // 2. Clipboard `image`, `files`, and `text` rows (`cb` mode).
    let png = crate::clipboard::encode_png_rgba(2, 2, &[200; 16]).unwrap();
    let clip_img = core
        .clipboard
        .record_image(&png, None, Some("SnippingTool".into()), 60_000)
        .unwrap();
    let clip_img_path = PathBuf::from(clip_img.file_path.as_deref().unwrap());
    assert!(clip_img_path.exists());
    let expected_clip_img =
        crate::drag_drop::validate_draggable_local_file(&clip_img_path).unwrap();

    let clip_files = core
        .clipboard
        .record_files(
            vec![
                file_a.to_string_lossy().into_owned(),
                file_b.to_string_lossy().into_owned(),
                root.join("vanished.txt").to_string_lossy().into_owned(),
            ],
            Some("Explorer".into()),
            61_000,
        )
        .unwrap();
    let clip_text = core
        .clipboard
        .record_text("plain text snippet", 62_000)
        .unwrap();

    let _ = core.handle_ui_message(UiToHost::SetClipboardConfig {
        enabled: true,
        limit: 200,
    });
    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: "cb ".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 2,
    });
    assert_eq!(core.results.len(), 3);
    assert!(
        core.results
            .iter()
            .all(|r| r.kind == ResultKind::ClipboardItem)
    );

    // Plain text clipboard row does not drag and does not emit an error toast.
    let text_drag = core.handle_ui_message(UiToHost::StartFileDrag {
        index: 0,
        expected_id: Some(clip_text.id.clone()),
        results_gen: None,
        paths: Vec::new(),
    });
    assert!(text_drag.is_empty());

    // Clipboard `image` row drags its persisted `clipboard-media/<id>.png` file.
    let img_clip_drag = core.handle_ui_message(UiToHost::StartFileDrag {
        index: 0,
        expected_id: Some(clip_img.id.clone()),
        results_gen: None,
        paths: Vec::new(),
    });
    assert!(img_clip_drag.iter().any(|e| matches!(
        e,
        HostEffect::StartFileDrag { path } if path == &expected_clip_img
    )));

    // Clipboard `files` row drags all resident local files while skipping vanished/non-resident items.
    let files_clip_drag = core.handle_ui_message(UiToHost::StartFileDrag {
        index: 0,
        expected_id: Some(clip_files.id.clone()),
        results_gen: None,
        paths: Vec::new(),
    });
    let dragged_clip_files = files_clip_drag
        .iter()
        .find_map(|e| match e {
            HostEffect::StartFilesDrag { paths } => Some(paths.clone()),
            _ => None,
        })
        .expect("clipboard files entry with 2 resident files must emit StartFilesDrag");
    assert_eq!(
        dragged_clip_files,
        vec![expected_file_a.clone(), expected_file_b.clone()]
    );

    // Clipboard multi-select combining screenshot PNG + copied files drags all 3 files together.
    let multi_clip_drag = core.handle_ui_message(UiToHost::StartFileDrag {
        index: 0,
        expected_id: Some(clip_img.id.clone()),
        results_gen: None,
        paths: vec![
            clip_img_path.to_string_lossy().into_owned(),
            file_a.to_string_lossy().into_owned(),
            file_b.to_string_lossy().into_owned(),
        ],
    });
    let dragged_multi_clips = multi_clip_drag
        .iter()
        .find_map(|e| match e {
            HostEffect::StartFilesDrag { paths } => Some(paths.clone()),
            _ => None,
        })
        .expect("multi-selected clipboard image + files must emit StartFilesDrag");
    assert_eq!(
        dragged_multi_clips,
        vec![expected_clip_img, expected_file_a, expected_file_b]
    );
}

#[test]
fn v17_clipboard_source_app_icon_uses_virtual_url_without_base64_bloat() {
    let temp = create_smoke_temp_dir().unwrap();
    let dir = &temp.0;
    let engine = EngineHandle::open(&dir.join("index.db")).unwrap();
    let settings_path = dir.join("settings.json");

    // 1x1 transparent PNG data URI registered on an AppEntry in AppCatalog.
    let tiny_png_uri = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=".to_string();
    let apps = AppCatalog::new(vec![crate::apps::AppEntry {
        id: "app:code".to_string(),
        name: "Code".to_string(),
        launch_path: PathBuf::from(
            r"C:\Users\alice\AppData\Local\Programs\Microsoft VS Code\Code.exe",
        ),
        subtitle: "Visual Studio Code".to_string(),
        keywords: vec!["vscode".to_string()],
        icon_data_uri: Some(tiny_png_uri),
        is_uwp: false,
    }]);

    let mut core = HostCore::new(
        engine,
        apps,
        WinSettings {
            onboarding_completed: true,
            clipboard_enabled: true,
            ..WinSettings::default()
        },
        settings_path,
        Box::new(SmokeMockDialog::default()),
        false,
        "zh-CN".to_string(),
    );

    let outcome = core.record_system_clipboard_change_with_source_path(
        777,
        false,
        Some("copied snippet from VS Code".to_string()),
        Some("Code".to_string()),
        Some(r"C:\Users\alice\AppData\Local\Programs\Microsoft VS Code\Code.exe".to_string()),
    );
    assert!(outcome.did_mutate());

    let _ = core.open_clipboard_history();
    let HostToUi::StateUpdate {
        panel_mode,
        clipboard_items,
        ..
    } = core.state_update_message()
    else {
        panic!("expected StateUpdate");
    };
    assert_eq!(panel_mode, "clipboard");
    assert_eq!(clipboard_items.len(), 1);
    let icon_url = clipboard_items[0]
        .source_app_icon
        .as_deref()
        .expect("clipboard item must resolve source_app_icon");
    assert!(
        icon_url.starts_with("https://lumen-local.invalid/icon/"),
        "source_app_icon must use virtual URL (zero base64 IPC bloat), got {icon_url}"
    );
}

#[test]
fn v17_compact_panel_layout_and_hidpi_clamping_shrink_footprint_without_clipping() {
    use lumen_domain::panel_layout::PanelDensity;

    let temp = create_smoke_temp_dir().unwrap();
    let dir = &temp.0;
    let engine = EngineHandle::open(&dir.join("index.db")).unwrap();
    let settings_path = dir.join("settings.json");
    let mut core = HostCore::new(
        engine,
        AppCatalog::default(),
        WinSettings {
            onboarding_completed: true,
            ..WinSettings::default()
        },
        settings_path.clone(),
        Box::new(SmokeMockDialog::default()),
        false,
        "en-US".to_string(),
    );

    let std_empty = core.current_logical_size();
    assert_eq!(std_empty, (680, 84));

    let effects = core.handle_ui_message(UiToHost::SetPanelLayout {
        density: PanelDensity::Compact,
        custom_width: Some(600),
    });
    assert!(effects.iter().any(|e| matches!(e, HostEffect::ResizePanel)));
    let cmp_empty = core.current_logical_size();
    assert_eq!(cmp_empty, (600, 70)); // 46 header + 24 footer

    let reloaded = WinSettings::load(&settings_path).unwrap();
    assert_eq!(reloaded.panel_density, PanelDensity::Compact);
    assert_eq!(reloaded.panel_custom_width, Some(600));

    // HiDPI 1920x1080 @ 200% (192 DPI -> 960x540 DIP): clamp to <=92% width & <=85% height.
    let (_, _, phys_w, phys_h) = compute_panel_window_rect((0, 0, 1920, 1080), (960, 504), 192);
    assert!(phys_w <= (1920 * 92) / 100 + 2);
    assert!(phys_h <= (1080 * 85) / 100 + 2);
}

#[test]
fn v17_explorer_fayt_unindexed_walk_virtual_fallback_locate_menu_and_unified_hook() {
    let temp = create_smoke_temp_dir().unwrap();
    let dir = &temp.0;
    let unindexed_folder = dir.join("ScratchDownloads");
    fs::create_dir_all(&unindexed_folder).unwrap();
    let target_file = unindexed_folder.join("财务报表2026.xlsx");
    fs::write(&target_file, b"demo").unwrap();

    let engine = EngineHandle::open(&dir.join("index.db")).unwrap();
    let settings_path = dir.join("settings.json");
    let mut core = HostCore::new(
        engine,
        AppCatalog::default(),
        WinSettings {
            onboarding_completed: true,
            explorer_quicklook_enabled: false,
            explorer_fayt_enabled: false,
            ..WinSettings::default()
        },
        settings_path,
        Box::new(SmokeMockDialog::default()),
        false,
        "zh-CN".to_string(),
    );

    // Enabling FAYT while QuickLook is OFF installs the unified hook (`SyncQuickLookHook(true)`).
    let enable_effects = core.handle_ui_message(UiToHost::SetExplorerFaytEnabled { enabled: true });
    assert!(
        enable_effects
            .iter()
            .any(|e| matches!(e, HostEffect::SyncQuickLookHook(true)))
    );

    // Activating FAYT on an unindexed local folder schedules a bounded walk and sets unindexed banner.
    let effects =
        core.activate_explorer_fayt(101, 202, Some(unindexed_folder.clone()), "cwbb".to_string());
    let walk_gen = effects
        .iter()
        .find_map(|e| match e {
            HostEffect::WalkFaytFolder {
                generation, folder, ..
            } => {
                assert_eq!(folder, &unindexed_folder);
                Some(*generation)
            }
            _ => None,
        })
        .expect("unindexed FAYT folder must emit WalkFaytFolder");

    let walk_res = crate::explorer_fayt::walk_unindexed_folder(
        &unindexed_folder,
        &AtomicBool::new(false),
        crate::explorer_fayt::FAYT_WALK_MAX_DEPTH,
        crate::explorer_fayt::FAYT_WALK_MAX_ENTRIES,
        Duration::from_secs(2),
    );
    let _ = core.handle_fayt_walk_completed(walk_gen, walk_res);
    assert_eq!(core.results.len(), 1);
    assert_eq!(core.results[0].title, "财务报表2026.xlsx");

    // Context menu promotes `locate_in_explorer` to #1 with `Enter` shortcut.
    let menu_effects = core.handle_ui_message(UiToHost::ToggleContextMenu);
    let items = menu_effects
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items }) => {
                Some(items.clone())
            }
            _ => None,
        })
        .expect("context menu must open");
    assert_eq!(items[0].id, "locate_in_explorer");
    assert_eq!(items[0].shortcut.as_deref(), Some("Enter"));

    // Running `locate_in_explorer` emits HostEffect::LocateInExplorer + HidePanel.
    let run_effects = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "locate_in_explorer".to_string(),
        path: target_file.to_string_lossy().into_owned(),
    });
    assert!(run_effects.iter().any(|e| matches!(
        e,
        HostEffect::LocateInExplorer { origin, .. }
            if origin.hwnd == 101 && origin.tab_hwnd == 202
    )));
    assert!(
        run_effects
            .iter()
            .any(|e| matches!(e, HostEffect::HidePanel))
    );

    // Virtual folder (None) falls back cleanly to unscoped search seeded with typed text.
    let _ = core.activate_explorer_fayt(101, 202, None, "calc".to_string());
    assert!(core.scope_stack.is_empty());
    assert_eq!(core.query, "calc");
    assert!(core.fayt_unindexed_folder.is_none());

    // Disabling FAYT when QuickLook is also OFF uninstalls the unified hook (`SyncQuickLookHook(false)`).
    let disable_effects =
        core.handle_ui_message(UiToHost::SetExplorerFaytEnabled { enabled: false });
    assert!(
        disable_effects
            .iter()
            .any(|e| matches!(e, HostEffect::SyncQuickLookHook(false)))
    );
}

#[test]
fn v17_clipboard_source_app_icons_resolve_past_index_11_and_add_folder_preserves_cache() {
    let temp = create_smoke_temp_dir().unwrap();
    let dir = &temp.0;
    let settings_path = dir.join("settings.json");
    let unindexed_folder = dir.join("project_alpha");
    fs::create_dir_all(&unindexed_folder).unwrap();
    fs::write(unindexed_folder.join("readme.md"), b"hello").unwrap();

    let engine = EngineHandle::open(&dir.join("index.db")).unwrap();
    let tiny_png_uri = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=".to_string();
    let apps = AppCatalog::new(vec![crate::apps::AppEntry {
        id: "app:code".to_string(),
        name: "Code".to_string(),
        launch_path: PathBuf::from(r"C:\Apps\Code.exe"),
        subtitle: "Visual Studio Code".to_string(),
        keywords: vec!["vscode".to_string()],
        icon_data_uri: Some(tiny_png_uri),
        is_uwp: false,
    }]);
    let mut core = HostCore::new(
        engine,
        apps,
        WinSettings {
            clipboard_enabled: true,
            onboarding_completed: true,
            ..WinSettings::default()
        },
        settings_path,
        Box::new(SmokeMockDialog::default()),
        false,
        "zh-CN".to_string(),
    );

    // Record 18 text clips so indices >= 12 exist.
    for i in 0..18 {
        let _ = core.record_system_clipboard_change_with_source_path(
            900 + i as u32,
            false,
            Some(format!("clip-entry-{i}")),
            Some("Code".to_string()),
            Some(r"C:\Apps\Code.exe".to_string()),
        );
    }
    let _ = core.open_clipboard_history();
    let HostToUi::StateUpdate {
        clipboard_items, ..
    } = core.state_update_message()
    else {
        panic!("expected StateUpdate");
    };
    assert_eq!(clipboard_items.len(), 18);
    assert!(
        clipboard_items[15]
            .source_app_icon
            .as_deref()
            .is_some_and(|u| u.starts_with("https://lumen-local.invalid/icon/")),
        "clipboard items past index 11 must resolve virtual source_app_icon URLs"
    );

    // Activate FAYT on an unindexed folder, seed cache, and run AddFolderToIndex:
    // verify `show_generation` bumped, `context_stripped_in_show` set, and cache preserved during async reindex.
    let before_gen = core.show_generation;
    let effects =
        core.activate_explorer_fayt(77, 88, Some(unindexed_folder.clone()), "read".to_string());
    assert!(core.show_generation > before_gen);
    assert!(core.context_stripped_in_show);
    let walk_gen = effects
        .iter()
        .find_map(|e| match e {
            HostEffect::WalkFaytFolder { generation, .. } => Some(*generation),
            _ => None,
        })
        .unwrap();
    let walk_res = crate::explorer_fayt::walk_unindexed_folder(
        &unindexed_folder,
        &AtomicBool::new(false),
        crate::explorer_fayt::FAYT_WALK_MAX_DEPTH,
        crate::explorer_fayt::FAYT_WALK_MAX_ENTRIES,
        Duration::from_secs(2),
    );
    let _ = core.handle_fayt_walk_completed(walk_gen, walk_res);
    assert!(core.fayt_unindexed_cache.is_some());

    let add_effects = core.handle_ui_message(UiToHost::AddFolderToIndex {
        path: unindexed_folder.to_string_lossy().into_owned(),
    });
    assert!(
        add_effects
            .iter()
            .any(|e| matches!(e, HostEffect::ApplyIndexScope(_))),
        "valid local directory must emit ApplyIndexScope"
    );
    assert!(
        core.fayt_unindexed_folder.is_none(),
        "unindexed banner should dismiss once accepted"
    );
    assert!(
        core.fayt_unindexed_cache.is_some(),
        "fayt_unindexed_cache must stay alive until background reindex completes"
    );
}

#[test]
fn v0170_clipboard_filter_ocr_vector_cleanup_and_zero_hydration_file_body_search() {
    let temp = create_smoke_temp_dir().unwrap();
    let dir = &temp.0;
    let index_db = dir.join("index.sqlite");
    let engine = EngineHandle::open(&index_db).unwrap();
    let settings = WinSettings {
        clipboard_enabled: true,
        file_indexing_enabled: true,
        gemma_semantic_enabled: true,
        embedding_backend: "local_openai".to_string(),
        local_openai_url: "http://127.0.0.1:11434".to_string(),
        local_openai_model: "nomic-embed-text".to_string(),
        ..WinSettings::default()
    };
    let settings_path = dir.join("settings.json");

    let mut core = HostCore::new(
        engine.clone(),
        AppCatalog::default(),
        settings,
        settings_path,
        Box::new(SmokeMockDialog::default()),
        false,
        "zh-CN".to_string(),
    );

    // 1. Seed text, image, file, and pinned clips + real indexed local vs cloud placeholder docs.
    let docs_dir = dir.join("docs");
    fs::create_dir_all(&docs_dir).unwrap();
    let local_indexed_path = docs_dir.join("local-contract.txt");
    let cloud_placeholder_path = docs_dir.join("cloud-contract.txt");
    fs::write(
        &local_indexed_path,
        "Confidential settlement clause aurora-9917 approved",
    )
    .unwrap();
    fs::write(
        &cloud_placeholder_path,
        "Cloud placeholder aurora-9917 must never match",
    )
    .unwrap();
    lumen::scan(
        &index_db,
        &lumen::Scope {
            roots: vec![docs_dir.clone()],
            documents: true,
            content_roots: Some(vec![docs_dir.clone()]),
            ..lumen::Scope::default()
        },
    )
    .unwrap();
    lumen::index_content(&index_db, 50).unwrap();
    let local_indexed_abs = fs::canonicalize(&local_indexed_path)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let cloud_placeholder_abs = fs::canonicalize(&cloud_placeholder_path)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    {
        let conn = rusqlite::Connection::open(&index_db).unwrap();
        conn.execute(
            "UPDATE item SET availability = 'placeholder' WHERE path = ?1",
            rusqlite::params![&cloud_placeholder_abs],
        )
        .unwrap();
    }
    // Remove both files from disk BEFORE searching to prove ZERO disk reads / ZERO cloud hydration!
    fs::remove_file(&local_indexed_path).unwrap();
    fs::remove_file(&cloud_placeholder_path).unwrap();

    let text_item = core
        .clipboard
        .record_text_with_source("Hello roadmap summary", 10_000, Some("Code".into()))
        .unwrap();
    let png = crate::clipboard::encode_png_rgba(2, 2, &[88; 16]).unwrap();
    let img_item = core
        .clipboard
        .record_image(&png, None, Some("SnippingTool".into()), 20_000)
        .unwrap();
    let local_file_clip = core
        .clipboard
        .record_files(vec![local_indexed_abs], Some("explorer".into()), 30_000)
        .unwrap();
    let cloud_file_clip = core
        .clipboard
        .record_files(vec![cloud_placeholder_abs], Some("explorer".into()), 31_000)
        .unwrap();
    core.clipboard.toggle_pin(&text_item.id);

    // 2. Open clipboard mode and test SetClipboardFilter + reset on hide/exit.
    let _ = core.open_clipboard_history();
    let filter_effects = core.handle_ui_message(UiToHost::SetClipboardFilter {
        filter: "image".to_string(),
    });
    let img_update = filter_effects.iter().find_map(|e| match e {
        HostEffect::SendToUi(HostToUi::ResultsUpdate {
            clipboard_items,
            clipboard_filter,
            clipboard_explicit_filter,
            ..
        }) => Some((clipboard_items, clipboard_filter, clipboard_explicit_filter)),
        _ => None,
    });
    let (items, eff_filter, explicit_filter) = img_update.expect("ResultsUpdate after filter");
    assert_eq!(eff_filter.as_deref(), Some("image"));
    assert_eq!(explicit_filter.as_deref(), None);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].id, img_item.id);

    // Switching to Pinned shows only pinned entry.
    let pin_effects = core.handle_ui_message(UiToHost::SetClipboardFilter {
        filter: "pinned".to_string(),
    });
    let pin_items = pin_effects
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ResultsUpdate {
                clipboard_items, ..
            }) => Some(clipboard_items),
            _ => None,
        })
        .expect("ResultsUpdate for pinned");
    assert_eq!(pin_items.len(), 1);
    assert_eq!(pin_items[0].id, text_item.id);

    // Closing panel resets clipboard_filter back to All.
    let _ = core.handle_ui_message(UiToHost::ClosePanel);
    assert_eq!(
        core.clipboard_filter,
        lumen_domain::clipboard_search::ClipboardKindFilter::All
    );

    // Leaving clipboard mode via QueryChanged also resets clipboard_filter back to All.
    let _ = core.open_clipboard_history();
    let _ = core.handle_ui_message(UiToHost::SetClipboardFilter {
        filter: "file".to_string(),
    });
    assert_eq!(
        core.clipboard_filter,
        lumen_domain::clipboard_search::ClipboardKindFilter::File
    );
    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: "normal query".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 2,
    });
    assert_eq!(
        core.clipboard_filter,
        lumen_domain::clipboard_search::ClipboardKindFilter::All
    );

    // 3. Auto-background OCR planned on non-sensitive image capture; sensitive text skipped from vectorization.
    let bg_img_effects = core.plan_clipboard_capture_effects(
        &crate::clipboard::ClipboardRecordOutcome::Recorded(img_item.clone()),
        false,
    );
    assert!(bg_img_effects.iter().any(|e| matches!(
        e,
        HostEffect::RunBackgroundClipboardOcr { clip_id, .. } if clip_id == &img_item.id
    )));

    let secret_outcome = core.record_system_clipboard_change_with_outcome(
        91,
        false,
        Some("OPENAI_API_KEY=sk-1234567890abcdefghijklmnop".to_string()),
        Some("Terminal".into()),
    );
    let secret_effects = core.plan_clipboard_capture_effects(&secret_outcome, false);
    assert!(
        !secret_effects
            .iter()
            .any(|e| matches!(e, HostEffect::IndexClipboardTexts { .. })),
        "sensitive secret clips must NEVER enqueue vector indexing"
    );

    // 4. Silent background OCR stores ocr_text without CopyText/Toast, refreshes clipboard mode,
    //    and skips sensitive OCR text from vector indexing while indexing safe OCR text.
    let _ = core.open_clipboard_history();
    let silent_secret_ocr = core.handle_clipboard_ocr_completed(
        &img_item.id,
        Ok("您的验证码 654321，请勿泄露".to_string()),
        true,
    );
    assert!(!silent_secret_ocr.iter().any(|e| matches!(
        e,
        HostEffect::CopyText { .. }
            | HostEffect::IndexClipboardTexts { .. }
            | HostEffect::SendToUi(HostToUi::Toast { .. })
    )));

    let silent_safe_ocr = core.handle_clipboard_ocr_completed(
        &img_item.id,
        Ok("Invoice 2026 Q4 Architecture Diagram".to_string()),
        true,
    );
    assert!(!silent_safe_ocr.iter().any(|e| matches!(
        e,
        HostEffect::CopyText { .. } | HostEffect::SendToUi(HostToUi::Toast { .. })
    )));
    assert!(silent_safe_ocr.iter().any(|e| matches!(
        e,
        HostEffect::IndexClipboardTexts { items, .. }
            if items.len() == 1 && items[0].id == img_item.id && items[0].text.contains("Invoice 2026")
    )));
    assert_eq!(
        core.clipboard
            .get_item(&img_item.id)
            .and_then(|it| it.ocr_text.as_deref()),
        Some("Invoice 2026 Q4 Architecture Diagram")
    );

    // 5. Enriched file-body search hits local indexed doc in SQLite and NEVER hydrates cloud placeholder.
    let query_effects = core.handle_ui_message(UiToHost::QueryChanged {
        query: "aurora-9917".to_string(),
        scope_stack: Vec::new(),
        mode: Some("clipboard".to_string()),
        query_gen: 3,
    });
    let (enr_gen, enr_vdb, mut enr_req) = query_effects
        .iter()
        .find_map(|e| match e {
            HostEffect::ScheduleClipboardEnrichedSearch {
                generation,
                vectors_db,
                request,
            } => Some((*generation, vectors_db.clone(), request.clone())),
            _ => None,
        })
        .expect("clipboard query >= 2 chars must emit ScheduleClipboardEnrichedSearch");

    // Disable semantic flags so we strictly verify file-body path spawns ZERO model sessions.
    enr_req.allow_text_semantic = false;
    enr_req.allow_image_semantic = false;
    let hits = engine
        .search_clipboard_enriched(&enr_vdb, &enr_req)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, local_file_clip.id);
    assert_eq!(
        hits[0].match_kind,
        lumen_domain::clipboard_search::ClipboardMatchKind::FileBody
    );
    assert!(
        hits[0]
            .excerpt
            .as_deref()
            .is_some_and(|e| e.contains("aurora-9917"))
    );
    assert!(!hits.iter().any(|h| h.id == cloud_file_clip.id));
    assert!(!local_indexed_path.exists());
    assert!(!cloud_placeholder_path.exists());

    // Stale generation is ignored; active generation fuses into ResultsUpdate with match_kind & excerpt!
    assert!(
        core.handle_clipboard_enriched_search_completed(enr_gen.saturating_sub(1), hits.clone())
            .is_empty()
    );
    let fused_effects = core.handle_clipboard_enriched_search_completed(enr_gen, hits);
    let fused_items = fused_effects
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ResultsUpdate {
                clipboard_items, ..
            }) => Some(clipboard_items),
            _ => None,
        })
        .expect("fused ResultsUpdate");
    assert_eq!(fused_items.len(), 1);
    assert_eq!(fused_items[0].id, local_file_clip.id);
    assert_eq!(fused_items[0].match_kind.as_deref(), Some("file_body"));
    assert!(
        fused_items[0]
            .match_excerpt
            .as_deref()
            .is_some_and(|e| e.contains("aurora-9917"))
    );

    // 6. Atomic vector cleanup on delete, batch delete, expiry sweep, and clear_all.
    let vdb = core.clipboard_vectors_db_path();
    let expiring_clip = match core.clipboard.record_text_with_ttl(
        "Your OTP is 492817",
        50_000,
        Some("Edge".into()),
        60,
    ) {
        crate::clipboard::ClipboardRecordOutcome::Recorded(it) => it,
        other => panic!("expected Recorded expiring clip, got {other:?}"),
    };
    {
        crate::security::write_private_atomic(&vdb, &[]).unwrap();
        let conn = rusqlite::Connection::open(&vdb).unwrap();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS clip_vector (
                clip_id TEXT NOT NULL,
                digest TEXT NOT NULL,
                model_id TEXT NOT NULL,
                modality TEXT NOT NULL,
                dims INTEGER NOT NULL,
                vector BLOB NOT NULL,
                updated_at INTEGER NOT NULL,
                PRIMARY KEY (clip_id, model_id, modality)
            );",
        )
        .unwrap();
        for id in [
            text_item.id.as_str(),
            img_item.id.as_str(),
            local_file_clip.id.as_str(),
            expiring_clip.id.as_str(),
        ] {
            conn.execute(
                "INSERT INTO clip_vector(clip_id, digest, model_id, modality, dims, vector, updated_at)
                 VALUES (?1, 'd', 'gemma', 'text', 2, X'00000000', 1)",
                rusqlite::params![id],
            )
            .unwrap();
        }
    }
    let count_vec_id = |target_id: &str| -> i64 {
        let conn = rusqlite::Connection::open(&vdb).unwrap();
        conn.query_row(
            "SELECT COUNT(*) FROM clip_vector WHERE clip_id = ?1",
            rusqlite::params![target_id],
            |r| r.get(0),
        )
        .unwrap()
    };

    // Expiry sweep prunes expiring_clip's vector.
    assert_eq!(core.sweep_expired_clipboard_items(110_001), 1);
    assert_eq!(count_vec_id(&expiring_clip.id), 0);
    assert_eq!(count_vec_id(&img_item.id), 1);

    // Single delete prunes img_item's vector.
    let _ = core.handle_ui_message(UiToHost::ClipboardAction {
        action: "delete".to_string(),
        id: Some(img_item.id.clone()),
    });
    assert_eq!(count_vec_id(&img_item.id), 0);
    assert_eq!(count_vec_id(&local_file_clip.id), 1);

    // Batch delete prunes local_file_clip's vector.
    let _ = core.handle_ui_message(UiToHost::ClipboardDeleteMany {
        ids: vec![local_file_clip.id.clone()],
    });
    assert_eq!(count_vec_id(&local_file_clip.id), 0);
    assert_eq!(count_vec_id(&text_item.id), 1);

    // clear_all wipes all remaining vectors (including pinned).
    let _ = core.handle_ui_message(UiToHost::ClipboardAction {
        action: "clear_all".to_string(),
        id: None,
    });
    assert_eq!(count_vec_id(&text_item.id), 0);

    // 7. Regression: edit deduplication & merge capacity eviction prune orphaned vectors cleanly.
    let edit_a = core
        .clipboard
        .record_text_with_source("unique target text", 200_000, Some("Notepad".into()))
        .unwrap();
    let edit_b = core
        .clipboard
        .record_text_with_source("draft before dedup", 200_001, Some("Notepad".into()))
        .unwrap();
    {
        let conn = rusqlite::Connection::open(&vdb).unwrap();
        for id in [edit_a.id.as_str(), edit_b.id.as_str()] {
            conn.execute(
                "INSERT INTO clip_vector(clip_id, digest, model_id, modality, dims, vector, updated_at)
                 VALUES (?1, 'd', 'gemma', 'text', 2, X'00000000', 1)",
                rusqlite::params![id],
            )
            .unwrap();
        }
    }
    // Editing edit_b to match edit_a removes duplicate edit_a and must prune edit_a's vector.
    let _ = core.handle_ui_message(UiToHost::ClipboardEditText {
        id: edit_b.id.clone(),
        text: "unique target text".to_string(),
    });
    assert_eq!(count_vec_id(&edit_a.id), 0);
    assert_eq!(count_vec_id(&edit_b.id), 1);

    // Fill store to max_items (20) so merging two texts evicts the oldest unpinned clip and prunes its vector.
    core.clipboard.clear_all();
    core.clipboard.set_limit(20);
    let mut seeded_ids = Vec::new();
    for i in 0..20 {
        let item = core
            .clipboard
            .record_text_with_source(
                &format!("capacity-item-{i}"),
                300_000 + i as u64,
                Some("Code".into()),
            )
            .unwrap();
        seeded_ids.push(item.id);
    }
    let oldest_id = seeded_ids[0].clone();
    let newest_a = seeded_ids[19].clone();
    let newest_b = seeded_ids[18].clone();
    {
        let conn = rusqlite::Connection::open(&vdb).unwrap();
        for id in [oldest_id.as_str(), newest_a.as_str()] {
            conn.execute(
                "INSERT INTO clip_vector(clip_id, digest, model_id, modality, dims, vector, updated_at)
                 VALUES (?1, 'd', 'gemma', 'text', 2, X'00000000', 1)",
                rusqlite::params![id],
            )
            .unwrap();
        }
    }
    let _ = core.handle_ui_message(UiToHost::ClipboardMerge {
        ids: vec![newest_a.clone(), newest_b],
        separator: "\n".to_string(),
        copy_after: false,
    });
    assert!(core.clipboard.get_item(&oldest_id).is_none());
    assert_eq!(
        count_vec_id(&oldest_id),
        0,
        "merge capacity eviction must prune the evicted clip's vector"
    );
    assert_eq!(count_vec_id(&newest_a), 1);
}

#[test]
fn v0170_rc2_single_cjk_img_eligibility_structured_filters_and_backfill_lifecycle() {
    let temp = create_smoke_temp_dir().unwrap();
    let dir = &temp.0;
    let index_db = dir.join("index.sqlite");
    let engine = EngineHandle::open(&index_db).unwrap();
    let settings = WinSettings {
        clipboard_enabled: true,
        file_indexing_enabled: true,
        gemma_semantic_enabled: true,
        embedding_backend: "local_openai".to_string(),
        local_openai_url: "http://127.0.0.1:11434".to_string(),
        local_openai_model: "nomic-embed-text".to_string(),
        ..WinSettings::default()
    };
    let settings_path = dir.join("settings.json");

    let mut core = HostCore::new(
        engine.clone(),
        AppCatalog::default(),
        settings,
        settings_path,
        Box::new(SmokeMockDialog::default()),
        false,
        "zh-CN".to_string(),
    );

    let now_ms = current_unix_ms();

    // Seed normal text, sensitive API key, expiring OTP, and a >100 KiB image from WeChat.
    let safe_text_old = core
        .clipboard
        .record_text_with_source(
            "Quarterly planning doc",
            now_ms.saturating_sub(10_000),
            Some("Notion".into()),
        )
        .unwrap();
    let _secret_text = core
        .clipboard
        .record_text_with_source(
            "OPENAI_API_KEY=sk-1234567890abcdefghijklmnop",
            now_ms.saturating_sub(8_000),
            Some("Terminal".into()),
        )
        .unwrap();
    let _expiring_otp = core.clipboard.record_text_with_ttl(
        "Your OTP is 654321",
        now_ms.saturating_sub(6_000),
        Some("Edge".into()),
        60,
    );
    let safe_text_new = core
        .clipboard
        .record_text_with_source(
            "Architecture review notes",
            now_ms.saturating_sub(4_000),
            Some("Code".into()),
        )
        .unwrap();

    let mut noisy = vec![0u8; 200 * 200 * 4];
    let mut seed: u32 = 0xCAFE_BABE;
    for byte in &mut noisy {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *byte = (seed >> 24) as u8;
    }
    let big_png = crate::clipboard::encode_png_rgba(200, 200, &noisy).unwrap();
    assert!(big_png.len() > 102_400);
    let wechat_img = core
        .clipboard
        .record_image(
            &big_png,
            None,
            Some("WeChat".into()),
            now_ms.saturating_sub(1_000),
        )
        .unwrap();

    // 1. Opening clipboard mode emits ScheduleClipboardBackfill detecting ONLY non-sensitive clips
    //    (newest-first), skipping secrets/expiring clips, and queues un-OCR'd image once!
    let open_effects = core.open_clipboard_history();
    let plan = open_effects
        .iter()
        .find_map(|e| match e {
            HostEffect::ScheduleClipboardBackfill(plan) => Some(plan.clone()),
            _ => None,
        })
        .expect("open_clipboard_history must schedule backfill for unindexed clips");
    let text_ids: Vec<&str> = plan.text_items.iter().map(|it| it.id.as_str()).collect();
    assert_eq!(
        text_ids,
        vec![safe_text_new.id.as_str(), safe_text_old.id.as_str()],
        "backfill must be newest-first and skip sensitive/expiring clips"
    );
    assert_eq!(plan.ocr_items.len(), 1);
    assert_eq!(plan.ocr_items[0].id, wechat_img.id);

    // StateUpdate while backfill starts reports localized progress pill and recent apps.
    let open_state = open_effects
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::StateUpdate {
                clipboard_recent_apps,
                clipboard_indexing_status,
                ..
            }) => Some((clipboard_recent_apps, clipboard_indexing_status)),
            _ => None,
        })
        .expect("StateUpdate on open_clipboard_history");
    assert!(open_state.0.iter().any(|app| app == "WeChat"));
    assert!(
        open_state.1.as_deref().is_some_and(|s| s.contains("0/2")),
        "expected active indexing status pill, got {:?}",
        open_state.1
    );

    // 2. Single-CJK query `img 人` parses as Image + "人" and triggers ScheduleClipboardEnrichedSearch!
    let cjk_effects = core.handle_ui_message(UiToHost::QueryChanged {
        query: "img 人".to_string(),
        scope_stack: Vec::new(),
        mode: Some("clipboard".to_string()),
        query_gen: 1,
    });
    let enr_req = cjk_effects
        .iter()
        .find_map(|e| match e {
            HostEffect::ScheduleClipboardEnrichedSearch { request, .. } => Some(request.clone()),
            _ => None,
        })
        .expect("`img 人` must trigger ScheduleClipboardEnrichedSearch via single-CJK eligibility");
    assert_eq!(enr_req.query, "img 人");
    assert!(enr_req.now_ms.is_some());
    let parsed_cjk = lumen_domain::clipboard_search::parse_clipboard_query_at(
        &enr_req.query,
        enr_req.ui_filter,
        enr_req.now_ms,
        enr_req.tz_offset_secs,
    );
    assert_eq!(
        parsed_cjk.filter,
        lumen_domain::clipboard_search::ClipboardKindFilter::Image
    );
    assert_eq!(parsed_cjk.text, "人");

    // 3. Intermediate backfill batch progress updates status pill AND re-schedules enriched search
    //    so newly indexed clips pop in live; completion clears clipboard_indexing_status to None!
    let mid_effects = core.handle_clipboard_backfill_progress(ClipboardBackfillProgress {
        indexed: 1,
        total: 2,
        done: false,
    });
    let mid_status = mid_effects
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ResultsUpdate {
                clipboard_indexing_status,
                ..
            }) => Some(clipboard_indexing_status.clone()),
            _ => None,
        })
        .expect("ResultsUpdate on mid-backfill progress");
    assert!(
        mid_status.as_deref().is_some_and(|s| s.contains("1/2")),
        "expected 1/2 progress pill, got {mid_status:?}"
    );
    assert!(
        mid_effects
            .iter()
            .any(|e| matches!(e, HostEffect::ScheduleClipboardEnrichedSearch { .. })),
        "completed backfill batch must re-schedule active eligible enriched search"
    );

    let done_effects = core.handle_clipboard_backfill_progress(ClipboardBackfillProgress {
        indexed: 2,
        total: 2,
        done: true,
    });
    let done_status = done_effects
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ResultsUpdate {
                clipboard_indexing_status,
                ..
            }) => Some(clipboard_indexing_status.clone()),
            _ => None,
        })
        .expect("ResultsUpdate on backfill completion");
    assert_eq!(
        done_status, None,
        "clipboard_indexing_status must clear to None once backfill completes"
    );

    // Pure photo OCR is attempted at most once per session: re-running backfill after indexing
    // texts into clipboard-vectors.sqlite returns None (zero redundant OCR or embedding!).
    let vdb = core.clipboard_vectors_db_path();
    {
        crate::security::write_private_atomic(&vdb, &[]).unwrap();
        let conn = rusqlite::Connection::open(&vdb).unwrap();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS clip_vector (
                clip_id TEXT NOT NULL,
                digest TEXT NOT NULL,
                model_id TEXT NOT NULL,
                modality TEXT NOT NULL,
                dims INTEGER NOT NULL,
                vector BLOB NOT NULL,
                updated_at INTEGER NOT NULL,
                PRIMARY KEY (clip_id, model_id, modality)
            );",
        )
        .unwrap();
        let prefix_model = "openai-local:nomic-embed-text@768";
        for item in [&safe_text_new, &safe_text_old] {
            conn.execute(
                "INSERT INTO clip_vector(clip_id, digest, model_id, modality, dims, vector, updated_at)
                 VALUES (?1, ?2, ?3, 'text', 2, X'00000000', 1)",
                rusqlite::params![item.id, item.vector_digest(), prefix_model],
            )
            .unwrap();
        }
    }
    assert!(
        core.build_schedule_clipboard_backfill_effect().is_none(),
        "already-indexed clips and already-attempted OCR photos must produce zero redundant backfill"
    );

    // 4. Unified structured filters `kind:image size:>100kb time:today app:WeChat` work in HostCore.
    let structured_effects = core.handle_ui_message(UiToHost::QueryChanged {
        query: "kind:image size:>100kb time:today app:WeChat".to_string(),
        scope_stack: Vec::new(),
        mode: Some("clipboard".to_string()),
        query_gen: 2,
    });
    let filtered_items = structured_effects
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ResultsUpdate {
                clipboard_items, ..
            }) => Some(clipboard_items.clone()),
            _ => None,
        })
        .expect("ResultsUpdate for structured clipboard filter query");
    assert_eq!(filtered_items.len(), 1);
    assert_eq!(filtered_items[0].id, wechat_img.id);

    // 5. Post-OCR secret screenshot vector cleanup: if an image vector was already written before
    //    OCR discovered an OTP/secret, handle_clipboard_ocr_completed MUST purge it atomically.
    {
        let conn = rusqlite::Connection::open(&vdb).unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO clip_vector(clip_id, digest, model_id, modality, dims, vector, updated_at)
             VALUES (?1, ?2, ?3, 'image', 2, X'00000000', 1)",
            rusqlite::params![wechat_img.id, wechat_img.vector_digest(), lumen::IMAGE_MODEL_ID],
        )
        .unwrap();
    }
    let count_img_vec = || -> i64 {
        let conn = rusqlite::Connection::open(&vdb).unwrap();
        conn.query_row(
            "SELECT COUNT(*) FROM clip_vector WHERE clip_id = ?1",
            rusqlite::params![wechat_img.id],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert_eq!(count_img_vec(), 1);
    let _ = core.handle_clipboard_ocr_completed(
        &wechat_img.id,
        Ok("您的验证码 654321，请勿泄露".to_string()),
        true,
    );
    assert_eq!(
        count_img_vec(),
        0,
        "post-OCR sensitive text detection must atomically purge any pre-existing image vector"
    );

    // 6. Windows HWND logical height preserves clipboard filter bar + filter hints strip (+32px)
    //    even in Compact density (580px) when a half-typed filter like `cb k` yields 0 lexical hits.
    core.settings_mut().panel_density = lumen_domain::panel_layout::PanelDensity::Compact;
    let compact_metrics = core.settings.panel_layout_metrics();
    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: "cb ".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 3,
    });
    assert!(!core.results.is_empty());
    let (_, h_cb_no_hints) = core.current_logical_size();

    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: "cb sz".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 4,
    });
    assert!(
        core.results.is_empty(),
        "half-typed `cb sz` has 0 lexical hits in this fixture"
    );
    let (_, h_cb_empty_with_hints) = core.current_logical_size();
    let min_expected_empty_hints_h = compact_metrics.header_height
        + compact_metrics.footer_height
        + 32
        + 32
        + compact_metrics.empty_height;
    assert!(
        h_cb_empty_with_hints >= min_expected_empty_hints_h,
        "empty clipboard query with active filter hints must reserve >= {min_expected_empty_hints_h}px (got {h_cb_empty_with_hints}px)"
    );

    // When a clipboard query with active filter hints DOES have matching results (e.g. `cb k` matches `sk-` / `cb a` matches "Architecture"),
    // HWND height expands by +32px over the non-hint clipboard height so `#filter-hints-strip` never clips.
    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: "cb k".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 5,
    });
    assert!(!core.results.is_empty());
    let (_, h_cb_nonempty_with_hints) = core.current_logical_size();
    assert_eq!(
        h_cb_nonempty_with_hints,
        h_cb_no_hints + 32,
        "active clipboard filter hints must add +32px to non-empty clipboard HWND height"
    );
}

#[test]
fn v0170_rc3_file_and_clipboard_sort_single_source_of_truth_and_ephemeral_reset() {
    let temp = create_smoke_temp_dir().unwrap();
    let docs = temp.0.join("Docs");
    fs::create_dir_all(&docs).unwrap();
    let big_file = docs.join("report-big.txt");
    let small_file = docs.join("report-small.txt");
    fs::write(&big_file, "a".repeat(4096)).unwrap();
    fs::write(&small_file, "a".repeat(64)).unwrap();

    let db = temp.0.join("test.sqlite");
    let scope = lumen::Scope {
        roots: vec![docs.clone()],
        documents: true,
        ..lumen::Scope::default()
    };
    lumen::scan(&db, &scope).unwrap();

    let mut core = make_host_core(&temp.0);

    // 1. Typing inline `report sort:size` exposes effective `file_sort: SizeDesc` in ResultsUpdate.
    let effs = core.handle_ui_message(UiToHost::QueryChanged {
        query: "report sort:size".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 1,
    });
    let (res_query, res_sort, res_sync) = effs
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ResultsUpdate {
                query,
                file_sort,
                force_query_sync,
                ..
            }) => Some((query.clone(), *file_sort, *force_query_sync)),
            _ => None,
        })
        .expect("ResultsUpdate emitted");
    assert_eq!(res_query, "report sort:size");
    assert_eq!(res_sort, lumen_domain::SearchSort::SizeDesc);
    assert!(!res_sync);
    assert_eq!(core.file_sort, lumen_domain::SearchSort::Relevance);

    // 2. Invoking SetFileSort strips conflicting inline `sort:size` with force_query_sync: true
    //    and re-runs search immediately (smallest first for SizeAsc).
    let set_effs = core.handle_ui_message(UiToHost::SetFileSort {
        sort: lumen_domain::SearchSort::SizeAsc,
    });
    let (after_query, after_sort, after_sync, after_titles) = set_effs
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ResultsUpdate {
                query,
                file_sort,
                force_query_sync,
                results,
                ..
            }) => Some((
                query.clone(),
                *file_sort,
                *force_query_sync,
                results.iter().map(|r| r.title.clone()).collect::<Vec<_>>(),
            )),
            _ => None,
        })
        .expect("SetFileSort must emit ResultsUpdate");
    assert_eq!(after_query, "report");
    assert_eq!(after_sort, lumen_domain::SearchSort::SizeAsc);
    assert!(
        after_sync,
        "stripping inline sort token must force query sync"
    );
    let small_pos = after_titles
        .iter()
        .position(|t| t == "report-small.txt")
        .unwrap();
    let big_pos = after_titles
        .iter()
        .position(|t| t == "report-big.txt")
        .unwrap();
    assert!(small_pos < big_pos);

    // 3. Clearing the query resets ephemeral file_sort back to Relevance.
    let clear_effs = core.handle_ui_message(UiToHost::QueryChanged {
        query: String::new(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 2,
    });
    assert_eq!(core.file_sort, lumen_domain::SearchSort::Relevance);
    assert!(clear_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::ResultsUpdate {
            file_sort: lumen_domain::SearchSort::Relevance,
            ..
        })
    )));

    // 4. ClosePanel / dismiss_transient_state resets file_sort to Relevance.
    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: "report".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 3,
    });
    let _ = core.handle_ui_message(UiToHost::SetFileSort {
        sort: lumen_domain::SearchSort::TimeDesc,
    });
    assert_eq!(core.file_sort, lumen_domain::SearchSort::TimeDesc);
    let _ = core.handle_ui_message(UiToHost::ClosePanel);
    assert_eq!(core.file_sort, lumen_domain::SearchSort::Relevance);

    // 5. Clipboard sorting: inline `cb sort:time-asc`, `cb sort:size`, UI `SetClipboardSort`,
    //    enriched fusion via `fuse_clipboard_hits_sorted`, and auto-reset on exit/hide.
    core.settings_mut().clipboard_enabled = true;
    core.clipboard.items.clear();
    let mk_clip = |id: &str, text: &str, ts_ms: u64| crate::clipboard::ClipboardHistoryItem {
        id: id.to_string(),
        kind: "text".to_string(),
        text: Some(text.to_string()),
        file_path: None,
        image_data_uri: None,
        paths: Vec::new(),
        sha256: None,
        source_app: Some("Notes".to_string()),
        source_app_path: None,
        pinned: false,
        alias: None,
        captured_at_ms: ts_ms,
        last_pasted_ms: None,
        expires_at_ms: None,
        ocr_text: None,
        byte_size: Some(text.len() as u64),
    };
    // Stored newest-first: c3 (3000ms, small) -> c2 (2000ms, huge) -> c1 (1000ms, medium).
    core.clipboard.items.push(mk_clip("c3", "budget ok", 3_000));
    core.clipboard
        .items
        .push(mk_clip("c2", &format!("budget {}", "z".repeat(400)), 2_000));
    core.clipboard
        .items
        .push(mk_clip("c1", "budget medium note here", 1_000));

    // Inline `cb sort:time-asc` orders oldest-first (c1 -> c2 -> c3).
    let cb_asc = core.handle_ui_message(UiToHost::QueryChanged {
        query: "cb budget sort:time-asc".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 4,
    });
    let (cb_ids, cb_sort, cb_exp_sort) = cb_asc
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ResultsUpdate {
                clipboard_items,
                clipboard_sort,
                clipboard_explicit_sort,
                ..
            }) => Some((
                clipboard_items
                    .iter()
                    .map(|it| it.id.clone())
                    .collect::<Vec<_>>(),
                *clipboard_sort,
                *clipboard_explicit_sort,
            )),
            _ => None,
        })
        .expect("clipboard ResultsUpdate");
    assert_eq!(cb_ids, vec!["c1", "c2", "c3"]);
    assert_eq!(cb_sort, lumen_domain::SearchSort::TimeAsc);
    assert_eq!(cb_exp_sort, Some(lumen_domain::SearchSort::TimeAsc));

    // Inline `cb sort:size` orders largest-first (c2 -> c1 -> c3) even though UI has no size button.
    let cb_size = core.handle_ui_message(UiToHost::QueryChanged {
        query: "cb budget sort:size".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 5,
    });
    let size_ids = cb_size
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ResultsUpdate {
                clipboard_items,
                clipboard_sort,
                ..
            }) => {
                assert_eq!(*clipboard_sort, lumen_domain::SearchSort::SizeDesc);
                Some(
                    clipboard_items
                        .iter()
                        .map(|it| it.id.clone())
                        .collect::<Vec<_>>(),
                )
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(size_ids, vec!["c2", "c1", "c3"]);

    // UI `SetClipboardSort { TimeDesc }` strips inline `sort:size`, preserves `cb budget`,
    // emits force_query_sync: true, and orders newest-first (c3 -> c2 -> c1).
    let ui_cb_sort = core.handle_ui_message(UiToHost::SetClipboardSort {
        sort: lumen_domain::SearchSort::TimeDesc,
    });
    let (stripped_q, ui_ids, ui_sort, ui_exp, ui_sync) = ui_cb_sort
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ResultsUpdate {
                query,
                clipboard_items,
                clipboard_sort,
                clipboard_explicit_sort,
                force_query_sync,
                ..
            }) => Some((
                query.clone(),
                clipboard_items
                    .iter()
                    .map(|it| it.id.clone())
                    .collect::<Vec<_>>(),
                *clipboard_sort,
                *clipboard_explicit_sort,
                *force_query_sync,
            )),
            _ => None,
        })
        .unwrap();
    assert_eq!(stripped_q, "cb budget");
    assert_eq!(ui_ids, vec!["c3", "c2", "c1"]);
    assert_eq!(ui_sort, lumen_domain::SearchSort::TimeDesc);
    assert_eq!(ui_exp, None);
    assert!(ui_sync);

    // Enriched semantic hit (c4, ts=2500ms) fuses monotonically into TimeAsc order (c1 -> c2 -> c4 -> c3).
    core.clipboard
        .items
        .push(mk_clip("c4", "quarterly fiscal ledger", 2_500));
    let _ = core.handle_ui_message(UiToHost::SetClipboardSort {
        sort: lumen_domain::SearchSort::TimeAsc,
    });
    let enriched_gen = core.clipboard_enriched_query_gen;
    let fused_effs = core.handle_clipboard_enriched_search_completed(
        enriched_gen,
        vec![lumen_domain::clipboard_search::ClipboardSearchHit {
            id: "c4".to_string(),
            match_kind: lumen_domain::clipboard_search::ClipboardMatchKind::SemanticText,
            score: 0.92,
            excerpt: None,
        }],
    );
    let fused_ids = fused_effs
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ResultsUpdate {
                clipboard_items, ..
            }) => Some(
                clipboard_items
                    .iter()
                    .map(|it| it.id.clone())
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .unwrap();
    assert_eq!(fused_ids, vec!["c1", "c2", "c4", "c3"]);

    // Exiting clipboard mode via QueryChanged resets clipboard_sort back to Relevance.
    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: "report".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 6,
    });
    assert_eq!(core.clipboard_sort, lumen_domain::SearchSort::Relevance);

    // 6. Opening `#file-sort-menu` on compact 0–1 result expands HWND height so all 5 options fit,
    //    and closing / selecting a sort collapses it back.
    core.settings_mut().panel_density = lumen_domain::panel_layout::PanelDensity::Compact;
    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: "zz_no_match_for_popover_check".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 7,
    });
    let (_, collapsed_h) = core.current_logical_size();
    let open_effs = core.handle_ui_message(UiToHost::SetFileSortMenuOpen { open: true });
    assert!(
        open_effs
            .iter()
            .any(|e| matches!(e, HostEffect::ResizePanel))
    );
    let (_, expanded_h) = core.current_logical_size();
    let metrics = core.settings().panel_layout_metrics();
    assert!(
        expanded_h >= metrics.header_height + metrics.footer_height + 156,
        "expanded HWND height ({expanded_h}) must accommodate 5-option #file-sort-menu above footer"
    );
    assert!(expanded_h > collapsed_h);
    let close_effs = core.handle_ui_message(UiToHost::SetFileSortMenuOpen { open: false });
    assert!(
        close_effs
            .iter()
            .any(|e| matches!(e, HostEffect::ResizePanel))
    );
    assert_eq!(core.current_logical_size().1, collapsed_h);
}

#[test]
fn v0170_rc3_context_menu_sort_submenus_for_file_and_clipboard() {
    let temp = create_smoke_temp_dir().unwrap();
    let docs = temp.0.join("Docs");
    fs::create_dir_all(&docs).unwrap();
    let big_file = docs.join("alpha-big.txt");
    let small_file = docs.join("alpha-small.txt");
    fs::write(&big_file, "a".repeat(8192)).unwrap();
    fs::write(&small_file, "a".repeat(32)).unwrap();

    let db = temp.0.join("test.sqlite");
    let scope = lumen::Scope {
        roots: vec![docs.clone()],
        documents: true,
        ..lumen::Scope::default()
    };
    lumen::scan(&db, &scope).unwrap();

    let mut core = make_host_core(&temp.0);
    core.locale = "zh-Hans".to_string();

    // 1. File search Ctrl+K menu appends `sort_menu` ("排序方式…") at the end.
    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: "alpha".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 1,
    });
    assert!(!core.results.is_empty());
    let file_idx = core
        .results
        .iter()
        .position(|r| r.kind == ResultKind::File)
        .expect("file result present");
    let open_effs = core.handle_ui_message(UiToHost::OpenContextMenuAt {
        index: file_idx,
        expected_id: None,
        results_gen: None,
    });
    let main_items = open_effs
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items }) => {
                Some(items.clone())
            }
            _ => None,
        })
        .expect("main file context menu opened");
    let last_item = main_items.last().expect("non-empty menu");
    assert_eq!(last_item.id, "sort_menu");
    assert_eq!(last_item.label, "排序方式…");
    assert_eq!(last_item.shortcut, None);

    // 2. Activating `sort_menu` opens the 6-item submenu (`sort_back` + 5 sort options, Relevance checked).
    let sub_effs = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "sort_menu".to_string(),
        path: String::new(),
    });
    let sub_items = sub_effs
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items }) => {
                Some(items.clone())
            }
            _ => None,
        })
        .expect("file sort submenu opened");
    assert_eq!(sub_items.len(), 6);
    assert_eq!(sub_items[0].id, "sort_back");
    assert_eq!(sub_items[0].label, "← 返回");
    assert_eq!(sub_items[1].id, "sort_set:relevance");
    assert_eq!(sub_items[1].label, "✓ 相关度");
    assert_eq!(sub_items[4].id, "sort_set:size_desc");
    assert_eq!(sub_items[4].label, "文件大小：从大到小");

    // 3. `sort_back` restores the top-level file context menu.
    let back_effs = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "sort_back".to_string(),
        path: String::new(),
    });
    assert!(back_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items })
            if items.last().is_some_and(|i| i.id == "sort_menu")
    )));

    // 4. Selecting `sort_set:size_desc` closes context menu, keeps panel open (no HidePanel),
    //    applies SizeDesc immediately (big before small), and reflects active sort in top-level label.
    let _ = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "sort_menu".to_string(),
        path: String::new(),
    });
    let set_effs = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "sort_set:size_desc".to_string(),
        path: String::new(),
    });
    assert!(set_effs.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: false, items }) if items.is_empty()
    )));
    assert!(
        !set_effs.iter().any(|e| matches!(e, HostEffect::HidePanel)),
        "selecting sort_set:* must keep launcher panel open"
    );
    let titles = set_effs
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ResultsUpdate {
                file_sort, results, ..
            }) => {
                assert_eq!(*file_sort, lumen_domain::SearchSort::SizeDesc);
                Some(results.iter().map(|r| r.title.clone()).collect::<Vec<_>>())
            }
            _ => None,
        })
        .expect("sort_set:size_desc must emit ResultsUpdate");
    let big_pos = titles.iter().position(|t| t == "alpha-big.txt").unwrap();
    let small_pos = titles.iter().position(|t| t == "alpha-small.txt").unwrap();
    assert!(big_pos < small_pos, "SizeDesc must sort big before small");

    // Reopening Ctrl+K shows active sort summary (`排序：大小 ↓…`) and checkmark on `sort_set:size_desc`.
    let reopen_effs = core.handle_ui_message(UiToHost::OpenContextMenuAt {
        index: 0,
        expected_id: None,
        results_gen: None,
    });
    let active_label = reopen_effs
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items }) => {
                items.last().map(|i| i.label.clone())
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(active_label, "排序：大小 ↓…");

    let sub_active = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "sort_menu".to_string(),
        path: String::new(),
    });
    assert!(sub_active.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items })
            if items.iter().any(|i| i.id == "sort_set:size_desc" && i.label == "✓ 文件大小：从大到小")
    )));
    let _ = core.handle_ui_message(UiToHost::ToggleContextMenu);

    // 5. Image search mode (`img sunset`) MUST NOT append `sort_menu` to File rows.
    core.query = "img sunset".to_string();
    core.results = vec![ResultRow {
        id: "img:1".to_string(),
        title: "sunset.png".to_string(),
        subtitle: docs.to_string_lossy().into_owned(),
        path: Some(big_file.to_string_lossy().into_owned()),
        kind: ResultKind::File,
        icon_data_uri: None,
        symbol: Some("image".to_string()),
        availability: Some("local".to_string()),
        category_badge: Some("PNG".to_string()),
        has_preview: true,
        snippet: None,
        pdf_page: None,
        highlight_ranges: Vec::new(),
        mtime: None,
        size_bytes: None,
    }];
    let img_menu = core.handle_ui_message(UiToHost::OpenContextMenuAt {
        index: 0,
        expected_id: None,
        results_gen: None,
    });
    assert!(img_menu.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items })
            if !items.iter().any(|i| i.id == "sort_menu")
    )));
    let _ = core.handle_ui_message(UiToHost::ToggleContextMenu);

    // 6. Clipboard Ctrl+K menu appends `clipboard_sort_menu`, opens 4-item submenu, supports `sort_back`,
    //    and `clipboard_sort_set:time_asc` updates clipboard order while keeping clipboard mode open.
    core.locale = "en".to_string();
    core.settings_mut().clipboard_enabled = true;
    core.clipboard.items.clear();
    let mk_clip = |id: &str, text: &str, ts_ms: u64| crate::clipboard::ClipboardHistoryItem {
        id: id.to_string(),
        kind: "text".to_string(),
        text: Some(text.to_string()),
        file_path: None,
        image_data_uri: None,
        paths: Vec::new(),
        sha256: None,
        source_app: Some("Notes".to_string()),
        source_app_path: None,
        pinned: false,
        alias: None,
        captured_at_ms: ts_ms,
        last_pasted_ms: None,
        expires_at_ms: None,
        ocr_text: None,
        byte_size: Some(text.len() as u64),
    };
    core.clipboard
        .items
        .push(mk_clip("c3", "note newest", 3_000));
    core.clipboard
        .items
        .push(mk_clip("c1", "note oldest", 1_000));

    let _ = core.handle_ui_message(UiToHost::QueryChanged {
        query: "cb note".to_string(),
        scope_stack: Vec::new(),
        mode: None,
        query_gen: 2,
    });
    let cb_open = core.handle_ui_message(UiToHost::OpenContextMenuAt {
        index: 0,
        expected_id: None,
        results_gen: None,
    });
    let cb_main_items = cb_open
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items }) => {
                Some(items.clone())
            }
            _ => None,
        })
        .expect("clipboard context menu opened");
    let cb_last = cb_main_items.last().expect("non-empty clipboard menu");
    assert_eq!(cb_last.id, "clipboard_sort_menu");
    assert_eq!(cb_last.label, "Sort Results…");

    let cb_sub = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "clipboard_sort_menu".to_string(),
        path: String::new(),
    });
    let cb_sub_items = cb_sub
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items }) => {
                Some(items.clone())
            }
            _ => None,
        })
        .expect("clipboard sort submenu opened");
    assert_eq!(cb_sub_items.len(), 4);
    assert_eq!(cb_sub_items[0].id, "sort_back");
    assert_eq!(cb_sub_items[0].label, "← Back");
    assert_eq!(cb_sub_items[1].id, "clipboard_sort_set:relevance");
    assert_eq!(cb_sub_items[1].label, "✓ Default");
    assert_eq!(cb_sub_items[2].id, "clipboard_sort_set:time_desc");
    assert_eq!(cb_sub_items[3].id, "clipboard_sort_set:time_asc");

    let cb_back = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "sort_back".to_string(),
        path: String::new(),
    });
    assert!(cb_back.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items })
            if items.last().is_some_and(|i| i.id == "clipboard_sort_menu")
    )));

    let _ = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "clipboard_sort_menu".to_string(),
        path: String::new(),
    });
    let cb_set = core.handle_ui_message(UiToHost::RunContextAction {
        action_id: "clipboard_sort_set:time_asc".to_string(),
        path: String::new(),
    });
    assert!(cb_set.iter().any(|e| matches!(
        e,
        HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: false, items }) if items.is_empty()
    )));
    assert!(!cb_set.iter().any(|e| matches!(e, HostEffect::HidePanel)));
    let (cb_mode, cb_sort, cb_ids) = cb_set
        .iter()
        .find_map(|e| match e {
            HostEffect::SendToUi(HostToUi::ResultsUpdate {
                panel_mode,
                clipboard_sort,
                clipboard_items,
                ..
            }) => Some((
                panel_mode.clone(),
                *clipboard_sort,
                clipboard_items
                    .iter()
                    .map(|it| it.id.clone())
                    .collect::<Vec<_>>(),
            )),
            _ => None,
        })
        .expect("clipboard_sort_set:time_asc must emit ResultsUpdate");
    assert_eq!(cb_mode, "clipboard");
    assert_eq!(cb_sort, lumen_domain::SearchSort::TimeAsc);
    assert_eq!(cb_ids, vec!["c1", "c3"]);
}

#[test]
fn startup_clipboard_backfill_drops_refcell_borrow_and_dwm_backdrop_respects_opaque_opt_out() {
    assert!(!super::should_enable_dwm_backdrop(true, false));
    assert!(!super::should_enable_dwm_backdrop(false, false));
    assert!(!super::should_enable_dwm_backdrop(false, true));
    assert!(super::should_enable_dwm_backdrop(true, true));

    let temp = create_smoke_temp_dir().unwrap();
    let mut core = make_host_core(&temp.0);
    core.settings_mut().clipboard_enabled = true;
    core.settings_mut().gemma_semantic_enabled = true;
    core.settings_mut().embedding_backend = "local_openai".to_string();
    core.settings_mut().local_openai_model = "nomic-embed-text".to_string();
    core.clipboard.items.clear();
    core.clipboard
        .items
        .push(crate::clipboard::ClipboardHistoryItem {
            id: "startup-clip-1".to_string(),
            kind: "text".to_string(),
            text: Some("startup clipboard backfill text".to_string()),
            file_path: None,
            image_data_uri: None,
            paths: Vec::new(),
            sha256: None,
            source_app: Some("Notes".to_string()),
            source_app_path: None,
            pinned: false,
            alias: None,
            captured_at_ms: 1_000,
            last_pasted_ms: None,
            expires_at_ms: None,
            ocr_text: None,
            byte_size: Some(31),
        });

    let core_cell = std::cell::RefCell::new(core);
    if let Some(effect) = super::take_startup_clipboard_backfill(&core_cell) {
        assert!(matches!(effect, HostEffect::ScheduleClipboardBackfill(_)));
        // Mirrors `runtime.execute_effects` -> `spawn_clipboard_backfill` calling `self.core.borrow()`.
        // Previously panicked with `RefCell already mutably borrowed` when `borrow_mut()` lived in
        // the `if let` scrutinee.
        let borrowed = core_cell
            .try_borrow()
            .expect("RefCell<HostCore> must not stay mutably borrowed during backfill dispatch");
        let _engine = borrowed.engine().clone();
    } else {
        panic!("expected ScheduleClipboardBackfill for unindexed text clip");
    }
}
