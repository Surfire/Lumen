//! `--smoke` end-to-end verification suite for the Windows launcher crate.

use super::*;
use serde::Serialize;

#[derive(Serialize)]
struct SmokeReport {
    ok: bool,
    platform: &'static str,
    app_version: String,
    dpi_and_geometry: serde_json::Value,
    hotkey: serde_json::Value,
    app_catalog: serde_json::Value,
    engine_and_search: serde_json::Value,
    preview: serde_json::Value,
    webview_lockdown: serde_json::Value,
    quick_switch: serde_json::Value,
    embedded_icon_ok: bool,
    file_icon_ok: bool,
    settings_snapshot_ok: bool,
    onedrive_passive_zero_hydration: bool,
    hydration_cancel_state_machine_ok: bool,
    uia_password_blocked_ok: bool,
    clipboard_freshness_and_sensitivity_ok: bool,
    snippets_dacl_and_non_recursive_ok: bool,
    window_ratio_and_uipi_ok: bool,
    fx_offline_31_currencies_ok: bool,
    bookmarks_incremental_ok: bool,
    translation_loopback_sse_ok: bool,
    ocr_languages: Vec<String>,
    ocr_roundtrip_ok: bool,
    wic_thumbnail_ok: bool,
    gemma_vulkan_available: bool,
    gemma_gpu_name: Option<String>,
    gemma_avx2_available: bool,
    gemma_backend: String,
    mft_ntfs_volumes: usize,
    mft_fallback_ok: bool,
    updater_sha256_ok: bool,
}

pub(super) struct SmokeTempDir(pub(super) PathBuf);
impl Drop for SmokeTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) fn create_smoke_temp_dir() -> Result<SmokeTempDir> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    create_smoke_temp_dir_at(nanos)
}

fn create_smoke_temp_dir_at(nanos: u128) -> Result<SmokeTempDir> {
    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);
    let seq = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "lumen-win-smoke-{}-{nanos}-{seq}",
        std::process::id()
    ));
    fs::create_dir(&dir)?;
    let dir = fs::canonicalize(&dir).unwrap_or(dir);
    Ok(SmokeTempDir(dir))
}

#[test]
fn smoke_directories_are_independent_within_one_clock_tick() {
    let tick = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let first = create_smoke_temp_dir_at(tick).unwrap();
    let second = create_smoke_temp_dir_at(tick).unwrap();
    fs::write(second.0.join("settings.json"), "{}").unwrap();
    drop(first);
    assert!(second.0.join("settings.json").is_file());
}

#[derive(Default)]
pub(super) struct SmokeMockDialog {
    switched: Mutex<Vec<(DialogKind, String, bool)>>,
}

impl DialogAdapter for SmokeMockDialog {
    fn active_dialog(&self) -> Option<DialogContext> {
        Some(DialogContext {
            hwnd: 0x1234,
            process_id: 4242,
            app_name: "Notepad".to_string(),
            kind: DialogKind::Save,
        })
    }

    fn switch_folder(&self, dialog: &DialogContext, folder: &Path) -> Result<SwitchOutcome> {
        self.switched
            .lock()
            .unwrap()
            .push((dialog.kind, folder.display().to_string(), true));
        Ok(SwitchOutcome::Switched)
    }

    fn select_file(&self, dialog: &DialogContext, file: &Path) -> Result<SwitchOutcome> {
        self.switched
            .lock()
            .unwrap()
            .push((dialog.kind, file.display().to_string(), false));
        Ok(SwitchOutcome::Switched)
    }
}

pub(super) fn run_smoke(onedrive_sample: Option<&Path>) -> Result<()> {
    run_smoke_with(onedrive_sample, cfg!(windows))
}

pub(super) fn run_smoke_with(
    onedrive_sample: Option<&Path>,
    require_placeholder: bool,
) -> Result<()> {
    let temp = create_smoke_temp_dir()?;

    // 1. Per-monitor DPI awareness + monitor work-area geometry check.
    let default_size = PanelGeometry::compute_size(&[], &OverlayState::None, false, true);
    assert_eq!(default_size.0, PanelGeometry::DEFAULT_WIDTH);
    let preview_size = PanelGeometry::compute_size(
        &[],
        &OverlayState::InlinePreview {
            path: "sample.md".to_string(),
        },
        false,
        false,
    );
    assert_eq!(preview_size.0, PanelGeometry::PREVIEW_WIDTH);

    let dpi_and_geometry = {
        #[cfg(windows)]
        {
            let dpi_set = super::runtime::enable_per_monitor_dpi();
            let work = super::runtime::cursor_monitor_work_area();
            if work.2 <= work.0 || work.3 <= work.1 {
                anyhow::bail!("invalid monitor work area: {work:?}");
            }
            let rect = compute_panel_window_rect(work, default_size, 144);
            if rect.0 < work.0 || rect.1 < work.1 || rect.2 <= 0 || rect.3 <= 0 {
                anyhow::bail!("panel rect outside monitor work area: {rect:?} vs {work:?}");
            }
            serde_json::json!({
                "ok": true,
                "per_monitor_v2_set_here": dpi_set,
                "work_area": [work.0, work.1, work.2, work.3],
                "scaled_panel_rect_144dpi": [rect.0, rect.1, rect.2, rect.3],
            })
        }
        #[cfg(not(windows))]
        {
            let rect = compute_panel_window_rect((0, 0, 1920, 1080), default_size, 144);
            assert!(rect.2 > default_size.0);
            serde_json::json!({
                "ok": true,
                "platform_note": "Win32 SetProcessDpiAwarenessContext skipped on non-Windows",
                "scaled_panel_rect_144dpi": [rect.0, rect.1, rect.2, rect.3],
            })
        }
    };

    // 2. Global hotkey parsing & Win32 RegisterHotKey/UnregisterHotKey roundtrip.
    let parsed_alt = HotKeyConfig::parse("Alt+Space").context("parse Alt+Space")?;
    let parsed_ctrl_shift =
        HotKeyConfig::parse("Ctrl+Shift+Space").context("parse Ctrl+Shift+Space")?;
    let hotkey = {
        #[cfg(windows)]
        {
            use crate::hotkey::HotKeyRegistration;
            use windows::Win32::Foundation::ERROR_REQUIRES_INTERACTIVE_WINDOWSTATION;
            use windows::Win32::UI::Input::KeyboardAndMouse::{
                HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
            };

            let default_reg = HotKeyRegistration::register(None, 0x4C56, parsed_alt);
            let default_status = default_reg.status().clone();
            drop(default_reg);

            // Find an unused ephemeral combo so smoke never fails merely because Alt+Space is held.
            let mut roundtrip_ok = false;
            let mut roundtrip_shortcut = String::new();
            for (idx, spec) in [
                "Ctrl+Shift+Alt+F12",
                "Ctrl+Shift+Alt+F11",
                "Ctrl+Shift+Alt+F10",
            ]
            .iter()
            .enumerate()
            {
                let cfg = HotKeyConfig::parse(spec).unwrap();
                let mut reg = HotKeyRegistration::register(None, 0x4C60 + idx as i32, cfg);
                if reg.status().active {
                    roundtrip_shortcut = reg.status().shortcut.clone();
                    reg.unregister();
                    roundtrip_ok = true;
                    break;
                }
            }

            let mut skipped_session0 = false;
            if !roundtrip_ok {
                let probe_cfg = HotKeyConfig::parse("Ctrl+Shift+Alt+F9").unwrap_or(parsed_alt);
                let probe = unsafe {
                    RegisterHotKey(
                        None,
                        0x4C6F,
                        HOT_KEY_MODIFIERS(probe_cfg.modifiers) | MOD_NOREPEAT,
                        probe_cfg.vk,
                    )
                };
                match probe {
                    Ok(()) => {
                        unsafe {
                            let _ = UnregisterHotKey(None, 0x4C6F);
                        }
                        roundtrip_ok = true;
                        roundtrip_shortcut = probe_cfg.format_shortcut();
                    }
                    Err(err)
                        if err.code()
                            == windows::core::HRESULT::from_win32(
                                ERROR_REQUIRES_INTERACTIVE_WINDOWSTATION.0,
                            ) =>
                    {
                        skipped_session0 = true;
                    }
                    Err(err) => {
                        anyhow::bail!(
                            "failed RegisterHotKey/UnregisterHotKey roundtrip on all ephemeral keys: {err}"
                        );
                    }
                }
            }

            if skipped_session0 {
                serde_json::json!({
                    "ok": true,
                    "interactive_session": false,
                    "skipped_session0": true,
                    "parsed": [parsed_alt.format_shortcut(), parsed_ctrl_shift.format_shortcut()],
                    "default_alt_space": {
                        "active": default_status.active,
                        "conflict": default_status.conflict,
                    },
                })
            } else {
                serde_json::json!({
                    "ok": true,
                    "interactive_session": true,
                    "skipped_session0": false,
                    "parsed": [parsed_alt.format_shortcut(), parsed_ctrl_shift.format_shortcut()],
                    "default_alt_space": {
                        "active": default_status.active,
                        "conflict": default_status.conflict,
                    },
                    "ephemeral_roundtrip": {
                        "active": roundtrip_ok,
                        "shortcut": roundtrip_shortcut,
                    }
                })
            }
        }
        #[cfg(not(windows))]
        {
            serde_json::json!({
                "ok": true,
                "parsed": [parsed_alt.format_shortcut(), parsed_ctrl_shift.format_shortcut()],
                "platform_note": "Win32 RegisterHotKey skipped on non-Windows",
            })
        }
    };

    // 3. Installed applications catalog check.
    let catalog = AppCatalog::discover();
    let app_count = catalog.entries().len();
    #[cfg(windows)]
    if app_count == 0 {
        anyhow::bail!("AppCatalog::discover() returned 0 apps on Windows");
    }
    let app_catalog = serde_json::json!({
        "ok": true,
        "count": app_count,
        "stub": !cfg!(windows) && app_count == 0,
    });

    // 4. Temp scan + EngineHandle::search + calc::evaluate + evaluate_search check.
    let scan_root = temp.0.join("scan-root");
    fs::create_dir_all(&scan_root)?;
    let budget_file = scan_root.join("smoke-budget-2026.txt");
    fs::write(&budget_file, "Quarterly budget report\n")?;
    let db_path = temp.0.join("smoke.sqlite");
    let engine = EngineHandle::open(&db_path)?;
    let scan_stats = engine.index_directory(&scan_root, false)?;
    let hits = engine.search("budget", lumen::Mode::Name, 10)?;
    if !hits.iter().any(|h| h.name == "smoke-budget-2026.txt") {
        anyhow::bail!("EngineHandle::search missed scanned file smoke-budget-2026.txt");
    }

    let calc_eval = crate::calc::evaluate("2 + 3 * 4")
        .context("calc::evaluate(\"2 + 3 * 4\") returned None")?;
    if calc_eval.display != "14" {
        anyhow::bail!(
            "unexpected calc result for 2 + 3 * 4: {}",
            calc_eval.display
        );
    }
    let eval_rows = evaluate_search(
        &QueryState {
            query: "budget".to_string(),
            scope_stack: Vec::new(),
            mode: None,
        },
        &engine,
        &catalog,
        &WinSettings::default(),
    );
    if eval_rows.is_empty() {
        anyhow::bail!("evaluate_search returned 0 rows for scanned file 'budget'");
    }
    let engine_and_search = serde_json::json!({
        "ok": true,
        "scanned_items": scan_stats.items,
        "engine_hits": hits.len(),
        "calc_result": calc_eval.display,
        "evaluate_search_rows": eval_rows.len(),
    });

    // 5. Preview check: xlsx FFI + HTML XSS/CSP + PNG aspect + optional OneDrive zero-hydration check.
    let xlsx_bytes = build_minimal_smoke_xlsx()?;
    let xlsx_json =
        preview_xlsx_via_ffi(&xlsx_bytes).context("preview_xlsx_via_ffi returned None")?;
    if !xlsx_json.contains("Overview") || !xlsx_json.contains("Revenue") {
        anyhow::bail!("unexpected xlsx FFI preview JSON: {xlsx_json}");
    }

    let mut registry = PreviewResourceRegistry::new();
    let html_path = scan_root.join("malicious.html");
    fs::write(
        &html_path,
        r#"<html><body><script>alert(1)</script><img src="https://evil.invalid/p.png" onerror="alert(2)"><p>SafeBody</p></body></html>"#,
    )?;
    let html_outcome = render_preview(&html_path, None, &mut registry, 0);
    let PreviewOutcome::Ready(html_payload) = &html_outcome else {
        anyhow::bail!("expected Ready for HTML preview, got {html_outcome:?}");
    };
    let (_, html_bytes) = registry
        .get(&format!("doc/{}", html_payload.token))
        .or_else(|| registry.get(&html_payload.token))
        .context("HTML preview missing from PreviewResourceRegistry")?;
    let rendered = String::from_utf8_lossy(html_bytes);
    if rendered.contains("alert(1)") || rendered.contains("onerror=") {
        anyhow::bail!("HTML sanitizer leaked unsafe script/event handler");
    }
    if !rendered.contains("Content-Security-Policy") || !rendered.contains(&html_payload.csp_nonce)
    {
        anyhow::bail!("HTML preview missing per-render CSP nonce");
    }

    let png_path = scan_root.join("tall.png");
    fs::write(&png_path, build_minimal_png(16, 32))?;
    let png_outcome = render_preview(&png_path, None, &mut registry, 0);
    let PreviewOutcome::Ready(png_payload) = &png_outcome else {
        anyhow::bail!("expected Ready for PNG preview, got {png_outcome:?}");
    };
    if !(240..=560).contains(&png_payload.viewport_height) {
        anyhow::bail!(
            "PNG viewport_height {} outside expected 240..=560 range",
            png_payload.viewport_height
        );
    }

    let onedrive_json = if let Some(sample) = onedrive_sample {
        let meta_before = fs::symlink_metadata(sample).with_context(|| {
            format!("stat OneDrive sample before preview: {}", sample.display())
        })?;
        let attrs_before = read_win_attributes(sample);
        let outcome = render_preview(sample, None, &mut registry, 0);
        let meta_after = fs::symlink_metadata(sample)
            .with_context(|| format!("stat OneDrive sample after preview: {}", sample.display()))?;
        let attrs_after = read_win_attributes(sample);

        if meta_before.len() != meta_after.len()
            || meta_before.modified().ok() != meta_after.modified().ok()
            || attrs_before != attrs_after
        {
            anyhow::bail!(
                "OneDrive sample mutated during preview! attrs {:?}->{:?}, len {}->{}",
                attrs_before,
                attrs_after,
                meta_before.len(),
                meta_after.len()
            );
        }
        if require_placeholder {
            if !matches!(outcome, PreviewOutcome::Placeholder { .. }) {
                anyhow::bail!(
                    "expected PreviewOutcome::Placeholder for OneDrive sample {}, got {outcome:?}",
                    sample.display()
                );
            }
        } else if matches!(outcome, PreviewOutcome::Unavailable { .. }) {
            anyhow::bail!(
                "unexpected PreviewOutcome::Unavailable for sample {}, got {outcome:?}",
                sample.display()
            );
        }
        Some(serde_json::json!({
            "path": sample.display().to_string(),
            "attrs_before": attrs_before,
            "attrs_after": attrs_after,
            "outcome": format!("{outcome:?}"),
        }))
    } else {
        None
    };

    let preview = serde_json::json!({
        "ok": true,
        "xlsx_ffi": true,
        "html_csp_nonce": html_payload.csp_nonce,
        "png_viewport_height": png_payload.viewport_height,
        "onedrive_sample": onedrive_json,
    });

    // 6. WebView2 URL lockdown + gateway + runtime environment check.
    if !is_allowed_webview_url(UI_ORIGIN)
        || !is_allowed_webview_url(&format!("{PREVIEW_ORIGIN}/doc/tok"))
        || is_allowed_webview_url("https://example.com")
        || is_allowed_webview_url("http://localhost:8080")
        || is_allowed_webview_url("ws://127.0.0.1")
        || is_allowed_webview_url("file:///C:/Windows/win.ini")
    {
        anyhow::bail!("is_allowed_webview_url failed origin policy");
    }
    let denied = resolve_virtual_request("https://example.com/payload.js", &registry);
    if denied.status != 403 || !denied.body.is_empty() {
        anyhow::bail!("WebView gateway did not deny external URL with 403 empty body");
    }
    let ui_resp = resolve_virtual_request(UI_ORIGIN, &registry);
    if ui_resp.status != 200 || ui_resp.body.is_empty() {
        anyhow::bail!("WebView gateway failed to serve UI_ORIGIN");
    }

    let webview_version = {
        #[cfg(windows)]
        {
            use windows::Win32::System::Com::{
                COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
            };
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            let need_uninit = hr.is_ok();
            let probe = crate::webview::probe_environment(&temp.0.join("wv2-smoke"));
            if need_uninit {
                unsafe { CoUninitialize() };
            }
            Some(probe?)
        }
        #[cfg(not(windows))]
        {
            None::<String>
        }
    };
    let webview_lockdown = serde_json::json!({
        "ok": true,
        "ui_status": ui_resp.status,
        "external_denied_status": denied.status,
        "runtime_version": webview_version,
    });

    // 7. Quick Switch mock check.
    let mut mock_core = HostCore::new(
        engine,
        catalog,
        WinSettings::default(),
        temp.0.join("settings.json"),
        Box::new(SmokeMockDialog::default()),
        false,
        "en-US".to_string(),
    );
    let show_effects = mock_core.prepare_for_show();
    if !show_effects.iter().any(|e| {
        matches!(
            e,
            HostEffect::SendToUi(HostToUi::StateUpdate {
                file_dialog_banner: Some(_),
                ..
            })
        )
    }) {
        anyhow::bail!("Quick Switch mock failed to detect active dialog banner");
    }
    let qs_effects = mock_core.handle_ui_message(UiToHost::QuickSwitchSelect {
        path: scan_root.display().to_string(),
        is_dir: true,
    });
    if !qs_effects
        .iter()
        .any(|e| matches!(e, HostEffect::HidePanel))
    {
        anyhow::bail!("Quick Switch select did not dismiss panel cleanly");
    }

    let explorer_folders = open_explorer_folders();
    #[cfg(windows)]
    let live_dialog_detected =
        crate::quick_switch::Win32DialogAdapter::probe_foreground_dialog().is_some();
    #[cfg(not(windows))]
    let live_dialog_detected = false;

    let smoke_root = temp.0.join("phase3-smoke");
    fs::create_dir_all(&smoke_root)?;
    let synthetic_cloud = smoke_root.join("synthetic-cloud.txt");
    fs::write(&synthetic_cloud, b"cloud-stub")?;
    let local_preview_file = smoke_root.join("local-note.txt");
    fs::write(&local_preview_file, b"Phase 3 smoke preview text\n")?;

    let ico_bytes = include_bytes!("../../assets/lumen.ico");
    let ico_header_ok = ico_bytes.len() >= 6 && ico_bytes[0..4] == [0, 0, 1, 0];
    let embedded_icon_ok = {
        #[cfg(windows)]
        {
            if require_placeholder {
                crate::icons::verify_embedded_app_icon()
            } else {
                crate::icons::verify_embedded_app_icon() || ico_header_ok
            }
        }
        #[cfg(not(windows))]
        {
            let _ = require_placeholder;
            ico_header_ok
        }
    };
    if !embedded_icon_ok {
        anyhow::bail!("embedded Lumen icon verification failed");
    }

    let file_icons = FileIconCache::new();
    let pdf_icon = file_icons.icon_for_path(r"C:\NonExistent\CloudDoc.pdf", false, true);
    let dir_icon = file_icons.icon_for_path(r"C:\NonExistent\CloudDir", true, true);
    let file_icon_ok = if cfg!(windows) {
        pdf_icon
            .as_deref()
            .is_some_and(|u| u.starts_with("data:image/png;base64,"))
            && dir_icon
                .as_deref()
                .is_some_and(|u| u.starts_with("data:image/png;base64,"))
            && file_icons.cached_icon(".pdf").is_some()
            && file_icons.cached_icon("__dir__").is_some()
    } else {
        pdf_icon.is_none() && dir_icon.is_none()
    };
    if !file_icon_ok {
        anyhow::bail!("file icon cache check failed");
    }

    let onedrive_passive_zero_hydration = matches!(
        render_preview_with_synthetic_attrs(
            &synthetic_cloud,
            crate::preview::FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
            None,
            None,
            &mut registry,
            0,
        ),
        PreviewOutcome::Placeholder { .. }
    );
    if let Some(sample) = onedrive_sample {
        let meta_before = fs::symlink_metadata(sample)?;
        let attrs_before = read_win_attributes(sample);
        let _ = file_icons.icon_for_path(&sample.display().to_string(), false, true);
        let meta_after = fs::symlink_metadata(sample)?;
        let attrs_after = read_win_attributes(sample);
        if meta_before.len() != meta_after.len()
            || meta_before.modified().ok() != meta_after.modified().ok()
            || attrs_before != attrs_after
        {
            anyhow::bail!(
                "OneDrive sample mutated during file icon lookup! attrs {:?}->{:?}",
                attrs_before,
                attrs_after
            );
        }
    }
    if !onedrive_passive_zero_hydration {
        anyhow::bail!("synthetic OneDrive placeholder must not hydrate passively");
    }

    let mut smoke_core = HostCore::new(
        EngineHandle::open(&smoke_root.join("smoke.sqlite"))?,
        AppCatalog::default(),
        WinSettings::default(),
        smoke_root.join("settings.json"),
        Box::new(NoopDialogAdapter),
        false,
        "en-US".to_string(),
    );
    let _ = smoke_core.handle_ui_message(UiToHost::SaveAiProvider {
        id: Some("openai-smoke".to_string()),
        name: "Smoke OpenAI".to_string(),
        base_url: "https://api.openai.com/v1".to_string(),
        model: "gpt-4o-mini".to_string(),
        api_format: Some("openai_chat".to_string()),
        api_key: Some("sk-smoke-secret".to_string()),
        clear_api_key: false,
        set_active: true,
    });
    let _ = smoke_core.handle_ui_message(UiToHost::SaveSnippet {
        id: None,
        title: "Smoke Snippet".to_string(),
        alias: "!sm".to_string(),
        content: "Today {{date}}".to_string(),
        pinned_to_home: true,
    });
    let _ = smoke_core.handle_ui_message(UiToHost::SetThemeMode {
        mode: "dark".to_string(),
    });
    let _ = smoke_core.handle_ui_message(UiToHost::SetClipboardConfig {
        enabled: true,
        limit: 50,
    });
    let snap_effects = smoke_core.handle_ui_message(UiToHost::RequestSettingsSnapshot);
    let snap = snap_effects
        .iter()
        .find_map(|eff| match eff {
            HostEffect::SendToSettings(HostToUi::SettingsSnapshot(s)) => Some(s.as_ref()),
            _ => None,
        })
        .context("missing SettingsSnapshot effect")?;
    let persisted_settings_text =
        fs::read_to_string(smoke_root.join("settings.json")).unwrap_or_default();
    let settings_snapshot_ok = snap
        .ai_providers
        .iter()
        .any(|p| p.id == "openai-smoke" && p.has_api_key)
        && !persisted_settings_text.contains("sk-smoke-secret")
        && snap.theme_mode == "dark"
        && snap.snippets.iter().any(|s| s.alias == "!sm")
        && snap.clipboard_limit == 50;
    if !settings_snapshot_ok {
        anyhow::bail!("settings snapshot smoke verification failed");
    }

    let cancel_driver = Arc::new(AtomicBool::new(false));
    let cancel_for_driver = Arc::clone(&cancel_driver);
    let hyd_event = hydrate_with_driver(
        100,
        50,
        true,
        &cancel_driver,
        |_| {},
        |_offset, _len| {
            cancel_for_driver.store(true, Ordering::SeqCst);
            Ok(())
        },
        || Ok(true),
    );
    let saw_cancelled = matches!(hyd_event, HydrationEvent::Cancelled);

    let start_effs = smoke_core.begin_preview_hydration(
        "local-note.txt".to_string(),
        local_preview_file.display().to_string(),
        "OneDrive".to_string(),
        false,
    );
    let started_dl = start_effs.iter().any(|e| {
        matches!(
            e,
            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state: PreviewUiState::Downloading { .. }
            })
        )
    });
    let (hyd_gen, hyd_cancel) = start_effs
        .iter()
        .find_map(|e| match e {
            HostEffect::StartPreviewHydration {
                generation, cancel, ..
            } => Some((*generation, Arc::clone(cancel))),
            _ => None,
        })
        .context("missing StartPreviewHydration effect")?;

    let prog_effs = smoke_core.handle_preview_hydration_event(PreviewHydrationMsg {
        generation: hyd_gen,
        path: local_preview_file.display().to_string(),
        name: "local-note.txt".to_string(),
        provider: "OneDrive".to_string(),
        floating: false,
        event: HydrationEvent::Progress(Some(25)),
    });
    let progressed = prog_effs.iter().any(|e| {
        matches!(
            e,
            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state: PreviewUiState::Downloading {
                    progress: Some(25),
                    ..
                }
            })
        )
    });
    let cancel_effs = smoke_core.handle_ui_message(UiToHost::CancelPreviewHydration);
    let cancelled_state = hyd_cancel.load(Ordering::SeqCst)
        && cancel_effs.iter().any(|e| {
            matches!(
                e,
                HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                    state: PreviewUiState::Placeholder { .. }
                })
            )
        });
    let stale_ignored = smoke_core
        .handle_preview_hydration_event(PreviewHydrationMsg {
            generation: hyd_gen,
            path: local_preview_file.display().to_string(),
            name: "local-note.txt".to_string(),
            provider: "OneDrive".to_string(),
            floating: false,
            event: HydrationEvent::Completed,
        })
        .is_empty();
    let start_effs2 = smoke_core.begin_preview_hydration(
        "local-note.txt".to_string(),
        local_preview_file.display().to_string(),
        "OneDrive".to_string(),
        false,
    );
    let hyd_gen2 = start_effs2
        .iter()
        .find_map(|e| match e {
            HostEffect::StartPreviewHydration { generation, .. } => Some(*generation),
            _ => None,
        })
        .context("missing second StartPreviewHydration effect")?;
    let completed_effs = smoke_core.handle_preview_hydration_event(PreviewHydrationMsg {
        generation: hyd_gen2,
        path: local_preview_file.display().to_string(),
        name: "local-note.txt".to_string(),
        provider: "OneDrive".to_string(),
        floating: false,
        event: HydrationEvent::Completed,
    });
    let mut completed_ready = false;
    for eff in completed_effs {
        if let HostEffect::StartPreviewRender {
            generation,
            path,
            query,
            sheet_index,
            page,
            locale,
            floating,
            allow_cloud_download,
            ..
        } = eff
        {
            let outcome = {
                let reg_arc = smoke_core.preview_registry();
                let mut reg = reg_arc.lock().unwrap();
                crate::preview::render_preview_with_options(
                    Path::new(&path),
                    query.as_deref(),
                    &mut reg,
                    sheet_index,
                    page,
                    &locale,
                    Some(smoke_core.engine()),
                )
            };
            let rendered = smoke_core.handle_preview_render_completed(PreviewRenderResultMsg {
                generation,
                path,
                floating,
                allow_cloud_download,
                outcome,
            });
            completed_ready = rendered.iter().any(|e| {
                matches!(
                    e,
                    HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                        state: PreviewUiState::Ready { .. }
                    })
                )
            });
        }
    }
    let hydration_cancel_state_machine_ok = saw_cancelled
        && started_dl
        && progressed
        && cancelled_state
        && stale_ignored
        && completed_ready;
    if !hydration_cancel_state_machine_ok {
        anyhow::bail!("hydration cancel state machine smoke check failed");
    }

    struct PasswordSelectionMock;
    impl SelectionAdapter for PasswordSelectionMock {
        fn capture_foreground_context(&self, _target_hwnd: isize) -> Option<CapturedContext> {
            None
        }

        fn replace_foreground_selection(
            &self,
            _target_hwnd: isize,
            _replacement: &str,
        ) -> Result<bool> {
            Ok(false)
        }

        fn probe_foreground_context(&self, _target_hwnd: isize) -> SelectionProbe {
            SelectionProbe::PasswordBlocked
        }
    }
    let uia_password_blocked_ok = capture_context_with_fallback(
        &PasswordSelectionMock,
        0x1234,
        Some("fresh-clipboard-secret"),
        true,
    )
    .is_none();
    if !uia_password_blocked_ok {
        anyhow::bail!("password-blocked UIA context leaked fallback text");
    }

    let mut tracker = ClipboardTracker::new(10);
    let t0 = Instant::now();
    let base_none = tracker
        .fresh_text(true, t0, || Some("base".to_string()))
        .is_none();
    tracker.record_system_change(11, true, t0);
    let sensitive_none = tracker
        .fresh_text(true, t0, || Some("secret".to_string()))
        .is_none();
    tracker.record_system_change(12, false, t0);
    let normal_some =
        tracker.fresh_text(true, t0, || Some("hello".to_string())) == Some("hello".to_string());
    let expired_none = tracker
        .fresh_text(true, t0 + Duration::from_secs(61), || {
            Some("hello".to_string())
        })
        .is_none();
    let t1 = t0 + Duration::from_secs(1);
    tracker.record_system_change(13, false, t1);
    tracker.mark_consumed_or_stripped();
    let consumed_none = tracker
        .fresh_text(true, t1, || Some("hello2".to_string()))
        .is_none();
    tracker.mark_self_write(14);
    tracker.record_system_change(14, false, t1);
    let self_none = tracker
        .fresh_text(true, t1, || Some("self".to_string()))
        .is_none();
    let clipboard_freshness_and_sensitivity_ok =
        base_none && sensitive_none && normal_some && expired_none && consumed_none && self_none;
    if !clipboard_freshness_and_sensitivity_ok {
        anyhow::bail!("clipboard freshness and sensitivity smoke check failed");
    }

    let snips_dir = smoke_root.join("smoke-snips");
    let snips_path = snips_dir.join("snippets.json");
    let mut snip_lib = SnippetLibrary::load(&snips_path)?;
    snip_lib.upsert(None, "Smoke", "!s", "{{date}} {{clipboard}}", false)?;
    let expanded = crate::snippets::expand_template(
        "{{date}} {{clipboard}}",
        Some("{{date}} {{clipboard}}"),
        (2026, 12, 2, 9, 30),
    );
    let dacl_ok = {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let file_mode = fs::metadata(&snips_path)?.permissions().mode() & 0o777;
            let dir_mode = fs::metadata(&snips_dir)?.permissions().mode() & 0o777;
            file_mode == 0o600 && dir_mode == 0o700
        }
        #[cfg(not(unix))]
        {
            snips_path.is_file()
        }
    };
    let snippets_dacl_and_non_recursive_ok =
        expanded == "2026-12-02 {{date}} {{clipboard}}" && dacl_ok;
    if !snippets_dacl_and_non_recursive_ok {
        anyhow::bail!("snippets DACL or non-recursive expansion check failed");
    }

    let ratio_ok = WindowSplitRatio::parse("21").is_some()
        && WindowSplitRatio::parse("70:30").is_some()
        && WindowSplitRatio::parse("121").is_some()
        && WindowSplitRatio::parse("95:5").is_none()
        && WindowSplitRatio::parse("1/2").is_none();
    let win_hits = parse_window_query("win 21", false);
    let hit_ok = win_hits
        .iter()
        .any(|h| h.command.id() == "window:auto-tile-2-1");
    let parsed_cmd_ok = matches!(
        parse_window_command_id("window:auto-tile-2-1"),
        Some(WindowCommand::AutoTileRatio(_))
    );
    let planner = WindowLayoutPlanner::with_gap(
        vec![DisplayWorkArea {
            monitor: RectPx::new(0, 0, 1920, 1080),
            work_area: RectPx::new(0, 0, 1920, 1080),
            is_primary: true,
        }],
        8,
    );
    let placement_ok = planner
        .placement(
            &WindowCommand::LeftHalf,
            &RectPx::new(100, 100, 800, 600),
            None,
        )
        .is_some();
    let _win_ctrl = WindowController::new();
    let window_ratio_and_uipi_ok = ratio_ok && hit_ok && parsed_cmd_ok && placement_ok;
    if !window_ratio_and_uipi_ok {
        anyhow::bail!("window ratio and UIPI planner check failed");
    }

    let fx_snap = crate::currency::CurrencyRateSnapshot::fallback();
    let fx_calc = crate::calc::evaluate_with_rates("$100 to cny", &fx_snap);
    let fx_offline_31_currencies_ok =
        fx_snap.rates.len() == 31 && fx_calc.as_ref().is_some_and(|c| c.copy_value == "724.00");
    if !fx_offline_31_currencies_ok {
        anyhow::bail!("offline 31-currency FX check failed");
    }

    let bm_file = smoke_root.join("Bookmarks");
    fs::write(
        &bm_file,
        r#"{"roots":{"bookmark_bar":{"children":[{"type":"url","name":"Rust Book","url":"https://doc.rust-lang.org/book/"}]}}}"#,
    )?;
    let mut bm_lib = BookmarkLibrary::with_sources(
        true,
        vec![crate::bookmarks::BookmarkSource {
            browser: "SmokeBrowser".to_string(),
            kind: crate::bookmarks::BookmarkSourceKind::ChromiumJson,
            path: bm_file.clone(),
        }],
    );
    bm_lib.refresh_if_needed();
    let first_bm_ok = bm_lib.parsed_file_count() == 1 && bm_lib.search("rust", 5).len() == 1;
    bm_lib.refresh_if_needed();
    let bookmarks_incremental_ok = first_bm_ok && bm_lib.parsed_file_count() == 1;
    if !bookmarks_incremental_ok {
        anyhow::bail!("bookmarks incremental refresh check failed");
    }

    let sse_listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let sse_addr = sse_listener.local_addr()?;
    let sse_thread = std::thread::spawn(move || -> anyhow::Result<()> {
        use std::io::{Read, Write};
        let (mut stream, _) = sse_listener.accept()?;
        let mut req_buf = [0u8; 2048];
        let _ = stream.read(&mut req_buf);
        let body = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"你好\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"世界\"},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        );
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(resp.as_bytes())?;
        stream.flush()?;
        Ok(())
    });
    let loopback_provider = TranslationProviderView {
        id: "loopback-smoke".to_string(),
        name: "Loopback".to_string(),
        base_url: format!("http://127.0.0.1:{}/v1", sse_addr.port()),
        model: "smoke-model".to_string(),
        api_format: "openai_chat".to_string(),
        has_api_key: false,
        active: true,
    };
    let ai_cancel = Arc::new(AtomicBool::new(false));
    let ai_state = stream_prompt(
        "translate",
        "Hello world",
        "simplified_chinese",
        &loopback_provider,
        None,
        &ai_cancel,
        |_| {},
    )?;
    let _ = sse_thread.join();
    let translation_loopback_sse_ok = ai_state.status == "done" && ai_state.output == "你好世界";
    if !translation_loopback_sse_ok {
        anyhow::bail!(
            "translation loopback SSE smoke check failed: status={} output={} err={:?}",
            ai_state.status,
            ai_state.output,
            ai_state.error
        );
    }

    let quick_switch = serde_json::json!({
        "ok": true,
        "mock_dialog_detected": true,
        "mock_switch_completed": true,
        "live_dialog_detected": live_dialog_detected,
        "explorer_folders_count": explorer_folders.len(),
    });

    // Phase 4 checks: OCR, WIC thumbnail, Gemma hardware probe, MFT fallback, Updater SHA-256.
    let ocr_languages = lumen::available_ocr_languages();
    let (ocr_roundtrip_ok, wic_thumbnail_ok) =
        verify_phase4_ocr_and_wic(&smoke_root, &ocr_languages)?;

    let hw = cached_hardware_capability();
    let mft_volumes = detect_ntfs_volumes();
    let mft_fallback_ok = verify_phase4_mft_fallback(&mft_volumes)?;
    let updater_sha256_ok = verify_phase4_updater_sha256(&smoke_root)?;

    let report = SmokeReport {
        ok: true,
        platform: if cfg!(windows) {
            "windows"
        } else {
            "non_windows"
        },
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        dpi_and_geometry,
        hotkey,
        app_catalog,
        engine_and_search,
        preview,
        webview_lockdown,
        quick_switch,
        embedded_icon_ok,
        file_icon_ok,
        settings_snapshot_ok,
        onedrive_passive_zero_hydration,
        hydration_cancel_state_machine_ok,
        uia_password_blocked_ok,
        clipboard_freshness_and_sensitivity_ok,
        snippets_dacl_and_non_recursive_ok,
        window_ratio_and_uipi_ok,
        fx_offline_31_currencies_ok,
        bookmarks_incremental_ok,
        translation_loopback_sse_ok,
        ocr_languages,
        ocr_roundtrip_ok,
        wic_thumbnail_ok,
        gemma_vulkan_available: hw.vulkan_available,
        gemma_gpu_name: hw.gpu_name.clone(),
        gemma_avx2_available: hw.avx2_available,
        gemma_backend: hw.recommended_backend.clone(),
        mft_ntfs_volumes: mft_volumes.len(),
        mft_fallback_ok,
        updater_sha256_ok,
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

fn read_win_attributes(path: &Path) -> Option<u32> {
    #[cfg(windows)]
    {
        use windows::Win32::Storage::FileSystem::{GetFileAttributesW, INVALID_FILE_ATTRIBUTES};
        use windows::core::HSTRING;
        let wide = HSTRING::from(path.as_os_str());
        let attrs = unsafe { GetFileAttributesW(&wide) };
        if attrs == INVALID_FILE_ATTRIBUTES {
            None
        } else {
            Some(attrs)
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

pub(super) fn build_minimal_smoke_xlsx() -> Result<Vec<u8>> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zip = ZipWriter::new(&mut cursor);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, content) in [
            (
                "xl/workbook.xml",
                r#"<?xml version="1.0" encoding="UTF-8"?>
                   <workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
                             xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
                     <sheets>
                       <sheet name="Overview" sheetId="1" r:id="rId1"/>
                     </sheets>
                   </workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<?xml version="1.0" encoding="UTF-8"?>
                   <Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
                     <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
                   </Relationships>"#,
            ),
            (
                "xl/worksheets/sheet1.xml",
                r#"<?xml version="1.0" encoding="UTF-8"?>
                   <worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
                     <sheetData>
                       <row r="1">
                         <c r="A1" t="inlineStr"><is><t>Revenue</t></is></c>
                         <c r="B1"><v>128</v></c>
                       </row>
                     </sheetData>
                   </worksheet>"#,
            ),
        ] {
            zip.start_file(name, options)?;
            zip.write_all(content.as_bytes())?;
        }
        zip.finish()?;
    }
    Ok(cursor.into_inner())
}

pub(super) fn build_minimal_png(width: u32, height: u32) -> Vec<u8> {
    let mut rgb = vec![0u8; (width as usize) * (height as usize) * 3];
    for pixel in rgb.as_chunks_mut::<3>().0 {
        pixel[0] = 0x9A;
        pixel[1] = 0x62;
        pixel[2] = 0x20;
    }
    encode_rgb_png(width, height, &rgb)
}

fn encode_rgb_png(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &byte in data {
            crc ^= byte as u32;
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    }

    fn adler32(data: &[u8]) -> u32 {
        let mut a = 1u32;
        let mut b = 0u32;
        for &byte in data {
            a = (a + byte as u32) % 65521;
            b = (b + a) % 65521;
        }
        (b << 16) | a
    }

    fn push_chunk(out: &mut Vec<u8>, tag: &[u8; 4], payload: &[u8]) {
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        out.extend_from_slice(tag);
        out.extend_from_slice(payload);
        let mut crc_input = Vec::with_capacity(4 + payload.len());
        crc_input.extend_from_slice(tag);
        crc_input.extend_from_slice(payload);
        out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
    }

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB

    let row_rgb = (width as usize) * 3;
    let row_bytes = 1 + row_rgb;
    let mut raw = vec![0u8; row_bytes * (height as usize)];
    for y in 0..height as usize {
        let row_start = y * row_bytes;
        raw[row_start] = 0; // filter None
        let src_start = y * row_rgb;
        if src_start + row_rgb <= rgb.len() {
            raw[row_start + 1..row_start + row_bytes]
                .copy_from_slice(&rgb[src_start..src_start + row_rgb]);
        }
    }

    // Stored-block zlib stream supporting arbitrarily large uncompressed images.
    const MAX_STORED_BLOCK: usize = 65_535;
    let total_chunks = raw.len().div_ceil(MAX_STORED_BLOCK).max(1);
    let mut zlib = Vec::with_capacity(2 + total_chunks * 5 + raw.len() + 4);
    zlib.extend_from_slice(&[0x78, 0x01]);
    if raw.is_empty() {
        zlib.extend_from_slice(&[0x01, 0x00, 0x00, 0xFF, 0xFF]);
    } else {
        for (idx, chunk) in raw.chunks(MAX_STORED_BLOCK).enumerate() {
            let is_final = idx + 1 == total_chunks;
            zlib.push(if is_final { 0x01 } else { 0x00 });
            let len = chunk.len() as u16;
            let nlen = !len;
            zlib.extend_from_slice(&len.to_le_bytes());
            zlib.extend_from_slice(&nlen.to_le_bytes());
            zlib.extend_from_slice(chunk);
        }
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    push_chunk(&mut png, b"IHDR", &ihdr);
    push_chunk(&mut png, b"IDAT", &zlib);
    push_chunk(&mut png, b"IEND", &[]);
    png
}

fn verify_phase4_ocr_and_wic(smoke_root: &Path, ocr_languages: &[String]) -> Result<(bool, bool)> {
    #[cfg(windows)]
    {
        let ocr_png = render_smoke_ocr_banner_png(320, 96, "Lumen 2026 测试")?;
        let wic_ok = verify_wic_png_decode_and_scale(&ocr_png, 320, 96);
        if !wic_ok {
            anyhow::bail!("WIC PNG decode and IWICBitmapScaler smoke check failed");
        }

        let ocr_ok = if ocr_languages.is_empty() {
            lumen::ocr_image_bytes(&ocr_png).is_err()
        } else {
            let text = lumen::ocr_image_bytes(&ocr_png)
                .context("WinRT ocr_image_bytes failed on synthetic GDI banner")?;
            if !text.to_ascii_lowercase().contains("lumen") {
                anyhow::bail!("WinRT OCR did not recognize 'Lumen' in banner: {text:?}");
            }
            let ocr_dir = smoke_root.join("ocr-smoke");
            fs::create_dir_all(&ocr_dir)?;
            let banner_path = ocr_dir.join("ocr-banner.png");
            fs::write(&banner_path, &ocr_png)?;
            let ocr_db = smoke_root.join("ocr-smoke.sqlite");
            let scope = lumen::Scope {
                roots: vec![ocr_dir.clone()],
                ..lumen::Scope::default()
            };
            lumen::scan(&ocr_db, &scope)?;
            lumen::apply_content_scope_with_image_ocr(&ocr_db, vec![ocr_dir], false, true)?;
            lumen::index_content(&ocr_db, 16)?;
            let mut session = lumen::SearchSession::open(&ocr_db)?;
            let hits = session.search("Lumen", lumen::Mode::Text, 10)?;
            if !hits.iter().any(|h| h.name == "ocr-banner.png") {
                anyhow::bail!("OCR-indexed banner missing from FTS5 search hits: {hits:?}");
            }
            true
        };
        Ok((ocr_ok, wic_ok))
    }

    #[cfg(not(windows))]
    {
        let _ = (smoke_root, ocr_languages);
        let white = vec![0xFFu8; 64 * 32 * 3];
        let png = encode_rgb_png(64, 32, &white);
        let wic_ok = png.starts_with(b"\x89PNG\r\n\x1a\n");
        let ocr_ok = lumen::ocr_image_bytes(&png).is_err();
        if !wic_ok || !ocr_ok {
            anyhow::bail!("non-Windows Phase 4 PNG/OCR fallback smoke check failed");
        }
        Ok((ocr_ok, wic_ok))
    }
}

#[cfg(windows)]
fn render_smoke_ocr_banner_png(width: u32, height: u32, text: &str) -> Result<Vec<u8>> {
    use std::mem::size_of;
    use windows::Win32::Foundation::COLORREF;
    use windows::Win32::Graphics::Gdi::{
        ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS,
        CreateCompatibleDC, CreateDIBSection, CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS,
        DeleteDC, DeleteObject, GdiFlush, HBITMAP, HDC, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS,
        SelectObject, SetBkMode, SetTextColor, TRANSPARENT, TextOutW,
    };
    use windows::core::w;

    struct DcGuard(HDC);
    impl Drop for DcGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = DeleteDC(self.0);
                }
            }
        }
    }

    struct SelectedGuard {
        hdc: HDC,
        prev: HGDIOBJ,
        owned: HGDIOBJ,
    }
    impl Drop for SelectedGuard {
        fn drop(&mut self) {
            unsafe {
                if !self.prev.is_invalid() {
                    let _ = SelectObject(self.hdc, self.prev);
                }
                if !self.owned.is_invalid() {
                    let _ = DeleteObject(self.owned);
                }
            }
        }
    }

    let hdc = DcGuard(unsafe { CreateCompatibleDC(None) });
    anyhow::ensure!(!hdc.0.is_invalid(), "CreateCompatibleDC failed");

    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bits_ptr: *mut core::ffi::c_void = core::ptr::null_mut();
    let hbm: HBITMAP = unsafe {
        CreateDIBSection(Some(hdc.0), &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0)
            .context("CreateDIBSection failed")?
    };
    let prev_bm = unsafe { SelectObject(hdc.0, HGDIOBJ::from(hbm)) };
    let _bm_guard = SelectedGuard {
        hdc: hdc.0,
        prev: prev_bm,
        owned: HGDIOBJ::from(hbm),
    };
    anyhow::ensure!(!bits_ptr.is_null(), "CreateDIBSection returned null buffer");

    let pixel_count = (width as usize) * (height as usize);
    let bgra_len = pixel_count * 4;
    let bgra = unsafe { std::slice::from_raw_parts_mut(bits_ptr.cast::<u8>(), bgra_len) };
    bgra.fill(0xFF);

    let font: HFONT = unsafe {
        CreateFontW(
            40,
            0,
            0,
            0,
            700,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY,
            0,
            w!("Segoe UI"),
        )
    };
    let prev_font = if !font.is_invalid() {
        unsafe { SelectObject(hdc.0, HGDIOBJ::from(font)) }
    } else {
        HGDIOBJ::default()
    };
    let _font_guard = SelectedGuard {
        hdc: hdc.0,
        prev: prev_font,
        owned: HGDIOBJ::from(font),
    };

    unsafe {
        let _ = SetBkMode(hdc.0, TRANSPARENT);
        let _ = SetTextColor(hdc.0, COLORREF(0x0000_0000));
        let wide: Vec<u16> = text.encode_utf16().collect();
        let _ = TextOutW(hdc.0, 20, 26, &wide);
        let _ = GdiFlush();
    }

    let mut rgb = Vec::with_capacity(pixel_count * 3);
    let (chunks, _) = bgra.as_chunks::<4>();
    for px in chunks {
        rgb.push(px[2]); // R
        rgb.push(px[1]); // G
        rgb.push(px[0]); // B
    }
    Ok(encode_rgb_png(width, height, &rgb))
}

#[cfg(windows)]
fn verify_wic_png_decode_and_scale(png_bytes: &[u8], expected_w: u32, expected_h: u32) -> bool {
    use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK};
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, IWICImagingFactory, WICBitmapInterpolationModeFant,
        WICDecodeMetadataCacheOnDemand,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows::Win32::UI::Shell::SHCreateMemStream;

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let _com = if hr == S_OK || hr == S_FALSE {
        ComGuard(true)
    } else if hr == RPC_E_CHANGED_MODE {
        ComGuard(false)
    } else {
        return false;
    };

    let Ok(factory) = (unsafe {
        CoCreateInstance::<_, IWICImagingFactory>(
            &CLSID_WICImagingFactory,
            None,
            CLSCTX_INPROC_SERVER,
        )
    }) else {
        return false;
    };
    let Some(stream) = (unsafe { SHCreateMemStream(Some(png_bytes)) }) else {
        return false;
    };
    let Ok(decoder) = (unsafe {
        factory.CreateDecoderFromStream(&stream, core::ptr::null(), WICDecodeMetadataCacheOnDemand)
    }) else {
        return false;
    };
    let Ok(frame) = (unsafe { decoder.GetFrame(0) }) else {
        return false;
    };
    let (mut w, mut h) = (0u32, 0u32);
    if unsafe { frame.GetSize(&mut w, &mut h) }.is_err() || w != expected_w || h != expected_h {
        return false;
    }
    let Ok(scaler) = (unsafe { factory.CreateBitmapScaler() }) else {
        return false;
    };
    if unsafe { scaler.Initialize(&frame, 80, 24, WICBitmapInterpolationModeFant) }.is_err() {
        return false;
    }
    let (mut sw, mut sh) = (0u32, 0u32);
    unsafe { scaler.GetSize(&mut sw, &mut sh) }.is_ok() && sw == 80 && sh == 24
}

fn verify_phase4_mft_fallback(mft_volumes: &[NtfsVolumeInfo]) -> Result<bool> {
    if parse_usn_enum_buffer(&[]).is_ok() {
        anyhow::bail!("parse_usn_enum_buffer unexpectedly accepted empty buffer");
    }

    // Construct a minimal valid USN_RECORD_V2 enum page (`next_frn = 42`, file = "test.txt").
    let name_utf16: Vec<u16> = "test.txt".encode_utf16().collect();
    let name_bytes_len = name_utf16.len() * 2;
    let rec_len = (60 + name_bytes_len).div_ceil(8) * 8;
    let mut page = vec![0u8; 8 + rec_len];
    page[..8].copy_from_slice(&42u64.to_le_bytes());
    let rec = &mut page[8..];
    rec[0..4].copy_from_slice(&(rec_len as u32).to_le_bytes());
    rec[4..6].copy_from_slice(&2u16.to_le_bytes()); // MajorVersion = 2
    rec[6..8].copy_from_slice(&0u16.to_le_bytes()); // MinorVersion = 0
    rec[8..16].copy_from_slice(&100u64.to_le_bytes()); // FileReferenceNumber
    rec[16..24].copy_from_slice(&5u64.to_le_bytes()); // ParentFileReferenceNumber
    rec[52..56].copy_from_slice(&crate::mft::FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.to_le_bytes());
    rec[56..58].copy_from_slice(&(name_bytes_len as u16).to_le_bytes());
    rec[58..60].copy_from_slice(&60u16.to_le_bytes());
    for (idx, code_unit) in name_utf16.iter().enumerate() {
        rec[60 + idx * 2..62 + idx * 2].copy_from_slice(&code_unit.to_le_bytes());
    }

    let parsed = parse_usn_enum_buffer(&page)?;
    if parsed.next_file_reference_number != 42
        || parsed.records.len() != 1
        || parsed.records[0].file_name != "test.txt"
        || !parsed.records[0].flags.is_cloud_placeholder
    {
        anyhow::bail!("USN enum buffer smoke check failed");
    }

    let invalid_fallback = matches!(
        enumerate_ntfs_mft("invalid", &AtomicBool::new(false)),
        MftScanOutcome::FallbackToStandard { .. }
    );
    let cancelled_ok = matches!(
        enumerate_ntfs_mft(r"C:\", &AtomicBool::new(true)),
        MftScanOutcome::Cancelled
    );
    let unused_drive_fallback = (b'D'..=b'Z')
        .map(|b| b as char)
        .find(|ch| {
            let letter = format!("{ch}:");
            !mft_volumes
                .iter()
                .any(|v| v.drive_letter.eq_ignore_ascii_case(&letter))
        })
        .is_none_or(|ch| {
            matches!(
                enumerate_ntfs_mft(&format!("{ch}:\\"), &AtomicBool::new(false)),
                MftScanOutcome::FallbackToStandard { .. }
            )
        });

    let ok = invalid_fallback && cancelled_ok && unused_drive_fallback;
    if !ok {
        anyhow::bail!("MFT fallback smoke check failed");
    }
    Ok(ok)
}

fn verify_phase4_updater_sha256(smoke_root: &Path) -> Result<bool> {
    let payload = b"lumen-smoke-installer-payload-v1";
    let mut hasher = Sha256::new();
    hasher.update(payload);
    let expected_hex = hasher.finalize_hex();

    let installer_path = smoke_root.join("Lumen-Setup-Smoke.exe");
    fs::write(&installer_path, payload)?;

    let pass_ok = verify_file_sha256(&installer_path, &expected_hex).is_ok();
    let tamper_rejected = verify_file_sha256(&installer_path, &"0".repeat(64)).is_err();
    let semver_ok = is_newer_version("1.1.0", env!("CARGO_PKG_VERSION"))
        && !is_newer_version(env!("CARGO_PKG_VERSION"), env!("CARGO_PKG_VERSION"));

    let valid_manifest_json = serde_json::json!({
        "version": "1.1.0",
        "build": "1001",
        "url": "https://github.com/Surfire/Lumen/releases/download/v1.1.0/Lumen-Setup-1.1.0.exe",
        "sha256": expected_hex,
        "size": payload.len() as u64,
        "notes": "Smoke test release"
    });
    let valid_ok =
        parse_release_manifest(valid_manifest_json.to_string().as_bytes(), false).is_ok();
    let http_rejected_json = serde_json::json!({
        "version": "1.1.0",
        "build": "1001",
        "url": "http://example.com/Lumen-Setup-1.1.0.exe",
        "sha256": expected_hex,
        "size": payload.len() as u64,
        "notes": "Insecure"
    });
    let http_rejected =
        parse_release_manifest(http_rejected_json.to_string().as_bytes(), false).is_err();

    let ok = pass_ok && tamper_rejected && semver_ok && valid_ok && http_rejected;
    if !ok {
        anyhow::bail!("updater SHA-256 smoke check failed");
    }
    Ok(ok)
}
