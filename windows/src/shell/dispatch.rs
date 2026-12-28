//! `UiToHost` message routing and Agent host coordination for [`HostCore`].

use super::*;

impl HostCore {
    pub fn handle_ui_message(&mut self, msg: UiToHost) -> Vec<HostEffect> {
        match msg {
            UiToHost::Ready => {
                self.main_dom_ready = true;
                self.client_query_gen = 0;
                self.pending_force_query_sync
                    .store(false, Ordering::Release);
                self.refresh_results();
                vec![self.state_update_effect(), HostEffect::ResizePanel]
            }
            UiToHost::WakeMetric {
                wake_id,
                input_ready_us,
                first_results_us,
                first_frame_proxy_us,
                result_count,
            } => {
                self.wake_telemetry.record_ui_receipt(
                    wake_id,
                    Instant::now(),
                    input_ready_us,
                    first_results_us,
                    first_frame_proxy_us,
                    result_count,
                );
                Vec::new()
            }
            UiToHost::QueryChanged {
                query,
                scope_stack,
                mode,
                query_gen,
            } => self.handle_query_changed(query, scope_stack, mode, query_gen),
            UiToHost::LoadMoreImages { query } => self.handle_load_more_images(query),
            UiToHost::MoveSelection { delta } => self.handle_move_selection(delta),
            UiToHost::Activate {
                index,
                alternate,
                expected_id,
                results_gen,
            } => self.handle_activate(index, alternate, expected_id, results_gen),
            UiToHost::ToggleContextMenu => self.handle_toggle_context_menu(),
            UiToHost::OpenContextMenuAt {
                index,
                expected_id,
                results_gen,
            } => self.handle_open_context_menu_at(index, expected_id, results_gen),
            UiToHost::RunContextAction { action_id, path } => {
                self.handle_run_context_action(action_id, path)
            }
            UiToHost::RunQuickAction { action_id } => self.handle_run_quick_action(&action_id),
            UiToHost::PushFolderScope { path, name } => self.handle_push_folder_scope(path, name),
            UiToHost::PopFolderScope => self.handle_pop_folder_scope(),
            UiToHost::ToggleInlinePreview => self.handle_toggle_inline_preview(),
            UiToHost::CloseInlinePreview => self.handle_close_inline_preview(),
            UiToHost::OpenFloatingPreview => self.handle_open_floating_preview(),
            UiToHost::CloseFloatingPreview => {
                self.cancel_preview_render();
                self.cancel_preview_hydration();
                self.reset_preview_session();
                if !matches!(self.overlay, OverlayState::InlinePreview { .. }) {
                    self.preview_state = PreviewUiState::Hidden;
                }
                vec![HostEffect::HideFloatingPreview]
            }
            UiToHost::NavigateFloatingPreview { delta } => self.navigate_floating_preview(delta),
            UiToHost::FloatingPreviewReady => {
                vec![HostEffect::SendToUi(HostToUi::FloatingPreviewUpdate {
                    state: self.floating_preview_state.clone(),
                    dark_mode: self.effective_dark_mode(),
                    locale: self.locale.clone(),
                    from_explorer: self.floating_preview_from_explorer,
                })]
            }
            UiToHost::ClosePanel => {
                self.dismiss_transient_state();
                vec![
                    HostEffect::HideFloatingPreview,
                    self.state_update_effect(),
                    HostEffect::HidePanel,
                ]
            }
            UiToHost::DismissCard => {
                let was_ai = self.ai_card_open;
                self.cancel_ai_prompt();
                self.ai_card_open = false;
                self.script_card_open = false;
                self.quick_tour_open = false;
                let mut effects = Vec::new();
                if was_ai {
                    effects.push(HostEffect::SendToUi(HostToUi::AiStreamUpdate(
                        TranslationStateView {
                            status: "idle".to_string(),
                            ..TranslationStateView::default()
                        },
                    )));
                }
                effects.push(HostEffect::ResizePanel);
                effects
            }
            UiToHost::QuickSwitchSelect { path, is_dir } => {
                if let Some(dialog) = self.active_dialog.clone() {
                    self.execute_quick_switch_target(dialog, &path, is_dir)
                } else {
                    vec![toast_error(
                        self.t("当前没有活动的文件对话框", "No active file dialog"),
                    )]
                }
            }
            UiToHost::QuickSwitchDismiss => {
                self.dialog_dismissed_in_show = true;
                self.active_dialog = None;
                self.quick_switch_folders.clear();
                self.refresh_results();
                vec![self.state_update_effect(), HostEffect::ResizePanel]
            }
            UiToHost::SetDefaultFileAction { action } => {
                self.settings_mut().set_default_file_action(action);
                let mut effects = self.persist_settings();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(
                    self.t("已更新默认文件操作", "Updated default file action"),
                ));
                effects
            }
            UiToHost::SetFolderAlias { alias, path } => {
                if !self
                    .settings_mut()
                    .set_folder_alias(&alias, PathBuf::from(&path))
                {
                    return vec![toast_error(self.t(
                        "文件夹别名不能为空或包含空格",
                        "Folder alias cannot be empty or contain spaces",
                    ))];
                }
                let normalized = alias.trim().trim_start_matches('@').to_ascii_lowercase();
                let mut effects = self.persist_settings();
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(if self.is_zh() {
                    format!("已保存文件夹别名 '{normalized}'")
                } else {
                    format!("Saved folder alias '{normalized}'")
                }));
                effects
            }
            UiToHost::RemoveFolderAlias { alias } => {
                let normalized = alias.trim().trim_start_matches('@').to_ascii_lowercase();
                self.settings_mut().remove_folder_alias(&alias);
                let mut effects = self.persist_settings();
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(if self.is_zh() {
                    format!("已移除文件夹别名 '{normalized}'")
                } else {
                    format!("Removed folder alias '{normalized}'")
                }));
                effects
            }
            UiToHost::SetHotKey {
                modifiers,
                vk,
                double_tap,
            } => {
                let candidate = if let Some(raw_dt) = double_tap
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let Some(modifier) =
                        lumen_domain::double_tap::DoubleTapModifier::parse_canonical(raw_dt)
                            .or_else(|| {
                                lumen_domain::double_tap::DoubleTapModifier::parse_modifier_name(
                                    raw_dt,
                                )
                            })
                    else {
                        let msg = if self.is_zh() {
                            "双击快捷键无效，请选择 Double+Ctrl / Double+Alt / Double+Shift / Double+Win"
                        } else {
                            "Invalid double-tap shortcut: choose Double+Ctrl, Double+Alt, Double+Shift, or Double+Win"
                        };
                        let mut effects = self.finish_hotkey_recording_effects();
                        effects.push(toast_error(msg));
                        effects.push(self.settings_snapshot_effect());
                        return effects;
                    };
                    HotKeyConfig::from_double_tap(modifier)
                } else {
                    let clean_mods = modifiers & 0x000F;
                    HotKeyConfig::new(clean_mods, vk)
                };
                if !candidate.is_valid() {
                    let msg = if self.is_zh() {
                        "快捷键无效，请使用组合键、双击修饰键、单按 Win / RWin 键或功能键"
                    } else {
                        "Invalid shortcut: use a modifier combo, double-tap modifier, standalone Win / RWin key, or F-key"
                    };
                    let mut effects = self.finish_hotkey_recording_effects();
                    effects.push(toast_error(msg));
                    effects.push(self.settings_snapshot_effect());
                    return effects;
                }
                if self.settings.clipboard_hotkey == Some(candidate) {
                    let msg = if self.is_zh() {
                        "此快捷键已用于全局剪贴板历史，请更换组合键或先修改剪贴板快捷键"
                    } else {
                        "This shortcut is already assigned to Global Clipboard History. Choose another or change the clipboard hotkey first."
                    };
                    let mut effects = self.finish_hotkey_recording_effects();
                    effects.push(toast_error(msg));
                    effects.push(self.settings_snapshot_effect());
                    return effects;
                }
                if let Some(tiling_act) = self.settings.tiling_hotkeys.find_action_for(candidate) {
                    let act_label = Self::localized_tiling_hotkey_label(tiling_act, self.locale());
                    let msg = if self.is_zh() {
                        format!(
                            "此快捷键已用于全局窗口平铺「{act_label}」，请更换组合键或先清除该平铺快捷键"
                        )
                    } else {
                        format!(
                            "This shortcut is already assigned to global tiling “{act_label}”. Choose another or clear that tiling hotkey first."
                        )
                    };
                    let mut effects = self.finish_hotkey_recording_effects();
                    effects.push(toast_error(msg));
                    effects.push(self.settings_snapshot_effect());
                    return effects;
                }
                if let Some(chord) = lumen_domain::keybindings::parse_global_hotkey_for_conflict(
                    Some(&candidate.format_shortcut()),
                ) && let Some(conflict_action) =
                    lumen_domain::keybindings::find_panel_conflict_for_global(
                        lumen_domain::keybindings::Platform::Windows,
                        &self.settings.keybindings,
                        chord,
                    )
                {
                    let action_name =
                        Self::localized_keybinding_action_name(conflict_action, self.is_zh());
                    let msg = if self.is_zh() {
                        format!(
                            "此快捷键已用于面板内「{action_name}」，请更换组合键或先修改该面板快捷键"
                        )
                    } else {
                        format!(
                            "This shortcut is already assigned to “{action_name}”. Choose another or rebind that action first."
                        )
                    };
                    let mut effects = self.finish_hotkey_recording_effects();
                    effects.push(toast_error(msg));
                    effects.push(self.settings_snapshot_effect());
                    return effects;
                }
                self.hotkey_recording = false;
                self.panel_keybinding_recording = false;
                self.pending_keybinding_conflict = None;
                self.settings_mut().hotkey = candidate;
                self.hotkey_status = HotKeyStatus {
                    active: false,
                    shortcut: self.settings.hotkey.format_shortcut(),
                    conflict: None,
                };
                let mut effects = self.persist_settings();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(HostEffect::RebindHotKey(self.settings.hotkey));
                effects
            }
            UiToHost::SetClipboardHotKey { shortcut } => {
                let trimmed = shortcut.as_deref().map(str::trim).filter(|s| !s.is_empty());
                let Some(spec) = trimmed else {
                    self.hotkey_recording = false;
                    self.panel_keybinding_recording = false;
                    self.settings_mut().clipboard_hotkey = None;
                    self.clipboard_hotkey_status = None;
                    let mut effects = self.persist_settings();
                    effects.push(self.settings_snapshot_effect());
                    effects.push(HostEffect::RebindClipboardHotKey(None));
                    effects.push(toast_info(
                        self.t("已清除剪贴板快捷键", "Cleared clipboard hotkey"),
                    ));
                    return effects;
                };
                let Some(candidate) = HotKeyConfig::parse(spec) else {
                    let msg = if self.is_zh() {
                        "剪贴板快捷键无效，请使用组合键或功能键"
                    } else {
                        "Invalid clipboard shortcut: use a modifier combo or F-key"
                    };
                    let mut effects = self.finish_hotkey_recording_effects();
                    effects.push(toast_error(msg));
                    effects.push(self.settings_snapshot_effect());
                    return effects;
                };
                if candidate.is_standalone_win_key() || candidate.is_double_tap() {
                    let msg = if self.is_zh() {
                        "单按 Win / RWin 键及双击修饰键仅支持主启动器，请为剪贴板历史使用组合键或功能键"
                    } else {
                        "Standalone Win / RWin tap and double-tap modifiers are reserved for the main launcher hotkey. Use a modifier combo or F-key for Clipboard History."
                    };
                    let mut effects = self.finish_hotkey_recording_effects();
                    effects.push(toast_error(msg));
                    effects.push(self.settings_snapshot_effect());
                    return effects;
                }
                if candidate == self.settings.hotkey {
                    let msg = if self.is_zh() {
                        "此快捷键已用于主启动器全局呼出，请更换其他组合键"
                    } else {
                        "This shortcut is already assigned to the main launcher hotkey. Choose a different combination."
                    };
                    let mut effects = self.finish_hotkey_recording_effects();
                    effects.push(toast_error(msg));
                    effects.push(self.settings_snapshot_effect());
                    return effects;
                }
                if let Some(tiling_act) = self.settings.tiling_hotkeys.find_action_for(candidate) {
                    let act_label = Self::localized_tiling_hotkey_label(tiling_act, self.locale());
                    let msg = if self.is_zh() {
                        format!("此快捷键已用于全局窗口平铺「{act_label}」，请更换其他组合键")
                    } else {
                        format!(
                            "This shortcut is already assigned to global tiling “{act_label}”. Choose a different combination."
                        )
                    };
                    let mut effects = self.finish_hotkey_recording_effects();
                    effects.push(toast_error(msg));
                    effects.push(self.settings_snapshot_effect());
                    return effects;
                }
                if let Some(chord) = lumen_domain::keybindings::parse_global_hotkey_for_conflict(
                    Some(&candidate.format_shortcut()),
                ) && let Some(conflict_action) =
                    lumen_domain::keybindings::find_panel_conflict_for_global(
                        lumen_domain::keybindings::Platform::Windows,
                        &self.settings.keybindings,
                        chord,
                    )
                {
                    let action_name =
                        Self::localized_keybinding_action_name(conflict_action, self.is_zh());
                    let msg = if self.is_zh() {
                        format!(
                            "此快捷键已用于面板内「{action_name}」，请更换组合键或先修改该面板快捷键"
                        )
                    } else {
                        format!(
                            "This shortcut is already assigned to “{action_name}”. Choose another or rebind that action first."
                        )
                    };
                    let mut effects = self.finish_hotkey_recording_effects();
                    effects.push(toast_error(msg));
                    effects.push(self.settings_snapshot_effect());
                    return effects;
                }
                self.hotkey_recording = false;
                self.panel_keybinding_recording = false;
                self.pending_keybinding_conflict = None;
                self.settings_mut().clipboard_hotkey = Some(candidate);
                self.clipboard_hotkey_status = Some(HotKeyStatus {
                    active: false,
                    shortcut: candidate.format_shortcut(),
                    conflict: None,
                });
                let mut effects = self.persist_settings();
                effects.push(self.settings_snapshot_effect());
                effects.push(HostEffect::RebindClipboardHotKey(Some(candidate)));
                effects
            }
            UiToHost::SetTilingHotKey { action, shortcut } => {
                self.handle_set_tiling_hotkey(&action, shortcut.as_deref())
            }
            UiToHost::SetHotKeyRecording { active } => {
                if !active && self.panel_keybinding_recording {
                    self.panel_keybinding_recording = false;
                    if !self.hotkey_recording {
                        return vec![HostEffect::SetPanelKeybindingRecording(false)];
                    }
                }
                if self.hotkey_recording == active {
                    return Vec::new();
                }
                self.hotkey_recording = active;
                vec![HostEffect::SetHotKeyRecording(active)]
            }
            UiToHost::SetPanelKeybindingRecording { active } => {
                if self.panel_keybinding_recording == active {
                    return Vec::new();
                }
                self.panel_keybinding_recording = active;
                vec![HostEffect::SetPanelKeybindingRecording(active)]
            }
            UiToHost::SetKeybinding {
                action_id,
                chord,
                conflict_mode,
            } => self.handle_set_keybinding(&action_id, chord.as_deref(), conflict_mode.as_deref()),
            UiToHost::ResetKeybinding { action_id } => self.handle_reset_keybinding(&action_id),
            UiToHost::ResetAllKeybindings => {
                if let Some(clip_hk) = self.settings.clipboard_hotkey
                    && let Some(clip_chord) =
                        lumen_domain::keybindings::parse_global_hotkey_for_conflict(Some(
                            &clip_hk.format_shortcut(),
                        ))
                    && let Some(conflict_action) =
                        lumen_domain::keybindings::find_panel_conflict_for_global(
                            lumen_domain::keybindings::Platform::Windows,
                            &std::collections::BTreeMap::new(),
                            clip_chord,
                        )
                {
                    let action_name =
                        Self::localized_keybinding_action_name(conflict_action, self.is_zh());
                    let msg = if self.is_zh() {
                        format!(
                            "恢复默认将与全局剪贴板快捷键（{}）和「{action_name}」冲突，请先修改或清除剪贴板快捷键",
                            clip_hk.format_shortcut()
                        )
                    } else {
                        format!(
                            "Resetting defaults conflicts with global Clipboard Hotkey ({}) on “{action_name}”. Change or clear the clipboard hotkey first.",
                            clip_hk.format_shortcut()
                        )
                    };
                    return vec![toast_error(msg), self.settings_snapshot_effect()];
                }
                for (tiling_act, tiling_hk) in self.settings.tiling_hotkeys.configured_entries() {
                    if let Some(tiling_chord) =
                        lumen_domain::keybindings::parse_global_hotkey_for_conflict(Some(
                            &tiling_hk.format_shortcut(),
                        ))
                        && let Some(conflict_action) =
                            lumen_domain::keybindings::find_panel_conflict_for_global(
                                lumen_domain::keybindings::Platform::Windows,
                                &std::collections::BTreeMap::new(),
                                tiling_chord,
                            )
                    {
                        let tiling_name =
                            Self::localized_tiling_hotkey_label(tiling_act, self.locale());
                        let action_name =
                            Self::localized_keybinding_action_name(conflict_action, self.is_zh());
                        let msg = if self.is_zh() {
                            format!(
                                "恢复默认将与全局平铺快捷键「{tiling_name}」（{}）和面板「{action_name}」冲突，请先修改或清除该平铺快捷键",
                                tiling_hk.format_shortcut()
                            )
                        } else {
                            format!(
                                "Resetting defaults conflicts with global tiling hotkey “{tiling_name}” ({}) on “{action_name}”. Change or clear it first.",
                                tiling_hk.format_shortcut()
                            )
                        };
                        return vec![toast_error(msg), self.settings_snapshot_effect()];
                    }
                }
                self.pending_keybinding_conflict = None;
                self.settings_mut().keybindings.clear();
                let mut effects = self.persist_settings();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(if self.is_zh() {
                    "已将全部面板快捷键恢复默认"
                } else {
                    "Reset all panel shortcuts to defaults"
                }));
                effects
            }
            UiToHost::DismissKeybindingConflict => {
                self.pending_keybinding_conflict = None;
                vec![self.settings_snapshot_effect()]
            }
            UiToHost::ImeComposition { active } => {
                self.ime_composing = active;
                Vec::new()
            }
            UiToHost::PreviewSheetSelect { index } => self.handle_preview_sheet_select(index),
            UiToHost::PreviewPdfPage { page } => self.handle_preview_pdf_page(page),
            UiToHost::OpenCitationPreview {
                path,
                query,
                pdf_page,
            } => self.handle_open_citation_preview(path, query, pdf_page),
            UiToHost::HydrateAndPreview { path, floating } => {
                if floating {
                    self.open_floating_preview_for_path(path, true)
                } else {
                    let mut effects = self.open_inline_preview_for_path(path, true);
                    effects.push(self.state_update_effect());
                    effects.push(HostEffect::ResizePanel);
                    effects
                }
            }
            UiToHost::CancelPreviewHydration => self.handle_cancel_preview_hydration(),
            UiToHost::OpenSettings { tab } => {
                self.dismiss_transient_state();
                self.pending_snippet_prefill = None;
                vec![
                    HostEffect::HideFloatingPreview,
                    HostEffect::HidePanel,
                    HostEffect::OpenSettingsWindow(tab),
                    HostEffect::RefreshSettingsProbes,
                ]
            }
            UiToHost::OpenSnippetsWithPrefill { content } => {
                self.dismiss_transient_state();
                self.pending_snippet_prefill = (!content.is_empty()).then_some(content);
                vec![
                    HostEffect::HideFloatingPreview,
                    HostEffect::HidePanel,
                    HostEffect::OpenSettingsWindow(Some("snippets".to_string())),
                    self.settings_snapshot_effect(),
                    HostEffect::RefreshSettingsProbes,
                ]
            }
            UiToHost::RequestSettingsSnapshot => {
                let _ = self.sweep_expired_clipboard_items(current_unix_ms());
                vec![
                    self.settings_snapshot_effect(),
                    HostEffect::RefreshSettingsProbes,
                ]
            }
            UiToHost::StripCapturedContext => {
                self.context_stripped_in_show = true;
                self.captured_context = None;
                self.mark_clipboard_consumed_or_stripped();
                vec![self.state_update_effect(), HostEffect::ResizePanel]
            }
            UiToHost::SetThemeMode { mode } => {
                self.settings_mut().set_theme_mode(&mode);
                let dark = self.effective_dark_mode();
                let mut effects = self.persist_settings();
                effects.push(HostEffect::UpdateTheme(dark));
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects
            }
            UiToHost::SetLocale { locale } => {
                let clean = crate::i18n::normalize_setting(locale.as_deref());
                self.settings_mut().locale = clean.clone();
                self.locale = if clean.is_none() && !self.system_locale.trim().is_empty() {
                    self.system_locale.clone()
                } else {
                    crate::i18n::AppLocale::resolve(clean.as_deref(), &self.system_locale)
                        .bcp47_region()
                        .to_string()
                };
                let mut effects = self.persist_settings();
                self.refresh_results();
                effects.push(HostEffect::UpdateLocale(self.is_zh()));
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(
                    self.t("已更新界面语言", "Updated display language"),
                ));
                effects
            }
            UiToHost::SetShowRecentFiles { enabled } => {
                self.settings_mut().show_recent_files = enabled;
                let mut effects = self.persist_settings();
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects
            }
            UiToHost::ImportMigration { path } => {
                match path.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
                    Some(raw_path) => self.apply_migration_from_path(Path::new(raw_path)),
                    None => vec![HostEffect::PickMigrationImport],
                }
            }
            UiToHost::ExportConfigBundle { path } => {
                match path.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
                    Some(raw_path) => self.export_config_bundle_to_path(Path::new(raw_path)),
                    None => vec![HostEffect::PickMigrationExport],
                }
            }
            UiToHost::ExportDiagnosticsReport { path } => {
                match path.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
                    Some(raw_path) => self.export_diagnostics_report_to_path(Path::new(raw_path)),
                    None => vec![HostEffect::PickDiagnosticsExport],
                }
            }
            UiToHost::SetLaunchAtLogin { enabled } => match set_launch_at_login_background(enabled)
            {
                Ok(()) => {
                    let mut effects = vec![toast_info(if enabled {
                        self.t("已开启开机自启动", "Enabled launch at sign-in")
                    } else {
                        self.t("已关闭开机自启动", "Disabled launch at sign-in")
                    })];
                    self.push_settings_snapshot_into(&mut effects);
                    effects
                }
                Err(err) => {
                    let msg = if self.is_zh() {
                        format!("更新开机自启动失败：{err}")
                    } else {
                        format!("Failed to update launch at sign-in: {err}")
                    };
                    let mut effects = vec![toast_error(msg)];
                    self.push_settings_snapshot_into(&mut effects);
                    effects
                }
            },
            UiToHost::SetClipboardConfig { enabled, limit } => {
                self.settings_mut().set_clipboard_config(enabled, limit);
                let before_len = self.clipboard.items.len();
                self.clipboard.set_limit(self.settings.clipboard_limit);
                if self.clipboard.items.len() != before_len {
                    self.note_clipboard_vectors_mutated();
                    let _ = self.save_clipboard_and_flush();
                    self.prune_clipboard_vectors_to_live();
                }
                if !enabled {
                    self.cancel_clipboard_backfill();
                }
                let mut effects = self.persist_settings();
                if enabled && let Some(backfill) = self.build_schedule_clipboard_backfill_effect() {
                    effects.push(backfill);
                }
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(HostEffect::ResizePanel);
                effects
            }
            UiToHost::SetClipboardFeedback { sound, hud } => {
                self.handle_set_clipboard_feedback(sound, hud)
            }
            UiToHost::SetClipboardIgnoredApps { apps } => {
                self.settings_mut().set_clipboard_ignored_apps(apps);
                let mut effects = self.persist_settings();
                effects.push(self.settings_snapshot_effect());
                effects
            }
            UiToHost::ResolveClipboardMigration {
                keep_enabled,
                clear_history,
            } => {
                self.settings_mut()
                    .resolve_clipboard_migration(keep_enabled);
                let mut effects = Vec::new();
                if clear_history {
                    self.cancel_clipboard_backfill();
                    let removed = self.clipboard.clear_all();
                    self.clear_all_clipboard_vectors();
                    self.mark_clipboard_consumed_or_stripped();
                    if matches!(
                        self.captured_context.as_deref(),
                        Some(CapturedContext::ClipboardText { .. })
                    ) {
                        self.captured_context = None;
                    }
                    if (removed > 0 || self.clipboard.path().exists())
                        && let Err(err) = self.save_clipboard_and_flush()
                    {
                        effects.push(toast_error(if self.is_zh() {
                            format!("清空剪贴板历史失败：{err}")
                        } else {
                            format!("Failed to clear clipboard history: {err}")
                        }));
                    }
                }
                effects.extend(self.persist_settings());
                if !keep_enabled {
                    self.cancel_clipboard_backfill();
                } else if let Some(backfill) = self.build_schedule_clipboard_backfill_effect() {
                    effects.push(backfill);
                }
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(HostEffect::ResizePanel);
                if keep_enabled {
                    effects.push(toast_info(
                        self.t("已保持开启剪贴板历史", "Kept clipboard history enabled"),
                    ));
                } else if clear_history {
                    effects.push(toast_info(self.t(
                        "已保持关闭并清空剪贴板历史",
                        "Kept clipboard history off and cleared history",
                    )));
                }
                effects
            }
            UiToHost::ClipboardAction { action, id } => self.handle_clipboard_action(&action, id),
            UiToHost::ClipboardEditText { id, text } => self.handle_clipboard_edit_text(&id, &text),
            UiToHost::ClipboardMerge {
                ids,
                separator,
                copy_after,
            } => self.handle_clipboard_merge(&ids, &separator, copy_after),
            UiToHost::SetClipDeleteConfirmation { enabled } => {
                self.settings_mut().skip_clip_delete_confirmation = !enabled;
                let mut effects = self.persist_settings();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects
            }
            UiToHost::CountClips {
                request_id,
                before_ms,
                kind,
            } => {
                let count = self
                    .clipboard
                    .items
                    .iter()
                    .filter(|item| item.matches_cleanup(before_ms, &kind))
                    .count();
                vec![HostEffect::SendToSettings(HostToUi::ClipCount {
                    request_id,
                    count,
                })]
            }
            UiToHost::CleanClips { before_ms, kind } => {
                let removed = self
                    .clipboard
                    .remove_matching(|item| item.matches_cleanup(before_ms, &kind));
                self.finish_clipboard_removal(Some(removed))
            }
            UiToHost::PasteClips {
                ids,
                results_gen,
                reopen,
            } => self.paste_clips(ids, results_gen, reopen),
            UiToHost::ClipboardDeleteMany { ids } => self.handle_clipboard_delete_many(&ids),
            UiToHost::SetClipboardFilter { filter } => {
                self.clipboard_filter = crate::clipboard::parse_clipboard_kind_filter(&filter);
                self.invalidate_clipboard_enriched_hits();
                self.selected_index = 0;
                self.refresh_results_with_options(true, true);
                let mut effects = Vec::new();
                if let Some(enriched) = self.build_schedule_clipboard_enriched_search_effect() {
                    effects.push(enriched);
                }
                effects.push(self.results_update_effect());
                effects.push(HostEffect::ResizePanel);
                effects
            }
            UiToHost::SetFileSort { sort } => self.apply_file_sort(sort),
            UiToHost::SetFileSortMenuOpen { open } => {
                let next = open
                    && !self.ai_card_open
                    && !self.script_card_open
                    && !self.script_arg_prompt_open
                    && !self.is_clipboard_panel_mode()
                    && matches!(self.overlay, OverlayState::None);
                if self.file_sort_menu_open == next {
                    Vec::new()
                } else {
                    self.file_sort_menu_open = next;
                    vec![HostEffect::ResizePanel]
                }
            }
            UiToHost::SetClipboardSort { sort } => self.apply_clipboard_sort(sort),
            UiToHost::SetClipboardSensitiveTtl { ttl_secs } => {
                let normalized =
                    lumen_domain::clipboard_policy::normalize_sensitive_ttl_secs(ttl_secs);
                self.settings_mut().clipboard_sensitive_ttl_secs = normalized;
                let _ = self.sweep_expired_clipboard_items(current_unix_ms());
                let mut effects = self.persist_settings();
                effects.push(HostEffect::ArmClipboardExpiryTimer(
                    self.next_clipboard_expiry_ms(),
                ));
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects
            }
            UiToHost::SetSelectionEnabled { enabled } => {
                self.settings_mut().selection_enabled = enabled;
                if !enabled
                    && matches!(
                        self.captured_context.as_deref(),
                        Some(
                            CapturedContext::SelectedText { .. }
                                | CapturedContext::SelectedFiles { .. }
                        )
                    )
                {
                    self.captured_context = None;
                }
                let mut effects = self.persist_settings();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects
            }
            UiToHost::SetBookmarksEnabled { enabled } => {
                self.settings_mut().bookmarks_enabled = enabled;
                self.bookmarks.set_enabled(enabled);
                let mut effects = self.persist_settings();
                if enabled {
                    effects.push(HostEffect::RefreshBookmarks);
                }
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects
            }
            UiToHost::SetBrowserTabsBlendEnabled { enabled } => {
                self.settings_mut().browser_tabs_blend_enabled = enabled;
                let mut effects = self.persist_settings();
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects
            }
            UiToHost::SetCurrencyAutoRefresh { enabled } => {
                self.settings_mut().currency_auto_refresh = enabled;
                self.currency_store.set_auto_refresh(enabled);
                let mut effects = self.persist_settings();
                effects.push(self.settings_snapshot_effect());
                effects
            }
            UiToHost::RefreshCurrencyRates => vec![HostEffect::RefreshCurrencyRates],
            UiToHost::SaveSnippet {
                id,
                title,
                alias,
                content,
                pinned_to_home,
            } => {
                match self
                    .snippets
                    .upsert(id.as_deref(), &title, &alias, &content, pinned_to_home)
                {
                    Ok(saved) => {
                        self.pending_snippet_prefill = None;
                        self.refresh_results();
                        vec![
                            self.state_update_effect(),
                            self.settings_snapshot_effect(),
                            toast_info(if self.is_zh() {
                                format!("已保存短语 '{}'", saved.alias)
                            } else {
                                format!("Saved snippet '{}'", saved.alias)
                            }),
                        ]
                    }
                    Err(err) => vec![
                        self.settings_snapshot_effect(),
                        toast_error(err.to_string()),
                    ],
                }
            }
            UiToHost::DeleteSnippet { id } => match self.snippets.delete(&id) {
                Ok(true) => {
                    self.refresh_results();
                    vec![
                        self.state_update_effect(),
                        self.settings_snapshot_effect(),
                        toast_info(self.t("已删除短语", "Deleted snippet")),
                    ]
                }
                Ok(false) => vec![toast_error(self.t("未找到该短语", "Snippet not found"))],
                Err(err) => vec![toast_error(err.to_string())],
            },
            UiToHost::ToggleSnippetPin { id } => match self.snippets.toggle_pin(&id) {
                Ok(_) => {
                    self.refresh_results();
                    vec![self.state_update_effect(), self.settings_snapshot_effect()]
                }
                Err(err) => vec![toast_error(err.to_string())],
            },
            UiToHost::PickFolderFor { target } => vec![HostEffect::PickFolderFor(target)],
            UiToHost::PickFileForDiagnosis => vec![HostEffect::PickFileForDiagnosis],
            UiToHost::ApplyIndexScope { scope } => vec![HostEffect::ApplyIndexScope(scope)],
            UiToHost::TriggerReindex => vec![HostEffect::TriggerReindex],
            UiToHost::VolumeAction { action, path } => self.handle_volume_action(&action, &path),
            UiToHost::RemoveQuickSwitchPin { path } => {
                let target_key = quick_switch_dedupe_key(&path);
                self.settings_mut()
                    .quick_switch_folders
                    .retain(|item| quick_switch_dedupe_key(&item.path) != target_key);
                let mut effects = self.persist_settings();
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(
                    self.t("已移除快速切换置顶目录", "Removed Quick Switch pin"),
                ));
                effects
            }
            UiToHost::AddQuickSwitchPin { path, name } => {
                if !self
                    .settings_mut()
                    .add_quick_switch_pin(PathBuf::from(&path), name)
                {
                    return vec![toast_error(
                        self.t("文件夹路径不能为空", "Folder path cannot be empty"),
                    )];
                }
                let mut effects = self.persist_settings();
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(
                    self.t("已置顶到快速切换", "Pinned folder for Quick Switch"),
                ));
                effects
            }
            UiToHost::SaveAiProvider {
                id,
                name,
                base_url,
                model,
                api_format,
                api_key,
                clear_api_key,
                set_active,
            } => self.handle_save_ai_provider(
                id,
                name,
                base_url,
                model,
                api_format,
                api_key,
                clear_api_key,
                set_active,
            ),
            UiToHost::DeleteAiProvider { id } => {
                let removed = self.settings_mut().delete_ai_provider(&id);
                let _ = self.secrets.remove_secret(&ai_provider_secret_key(&id));
                let mut effects = self.persist_settings();
                effects.push(self.settings_snapshot_effect());
                if removed {
                    effects.push(toast_info(
                        self.t("已移除 AI 服务商", "Removed AI provider"),
                    ));
                }
                effects
            }
            UiToHost::SetTranslationTargetLang { lang } => {
                self.settings_mut().set_translation_target_lang(&lang);
                let mut effects = self.persist_settings();
                effects.push(self.settings_snapshot_effect());
                effects
            }
            UiToHost::TestAiProvider { id } => self.handle_test_ai_provider(&id),
            UiToHost::FetchAiModels { base_url, api_key } => {
                let resolved_key = api_key
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .or_else(|| self.find_secret_for_base_url(&base_url));
                vec![HostEffect::FetchAiModels {
                    base_url,
                    api_key: resolved_key,
                }]
            }
            UiToHost::DiscoverMira { base_url } => self.handle_discover_mira(base_url),
            UiToHost::FetchProviderModels { provider_id } => {
                self.handle_fetch_provider_models(provider_id)
            }
            UiToHost::SetWebSearchConfig {
                enabled,
                provider,
                base_url,
                allow_fetch,
                api_key,
                clear_api_key,
            } => self.handle_set_web_search_config(
                enabled,
                provider,
                base_url,
                allow_fetch,
                api_key,
                clear_api_key,
            ),
            UiToHost::PollAsyncResults => {
                let mut effects = Vec::new();
                self.drain_pending_async_replies(&mut effects);
                effects
            }
            UiToHost::RunAiPrompt {
                mode,
                text,
                target_lang,
            } => self.handle_run_ai_prompt(mode, text, target_lang),
            UiToHost::CancelAiPrompt => {
                self.cancel_ai_prompt();
                self.ai_card_open = false;
                vec![
                    HostEffect::SendToUi(HostToUi::AiStreamUpdate(TranslationStateView {
                        status: "cancelled".to_string(),
                        ..TranslationStateView::default()
                    })),
                    HostEffect::ResizePanel,
                ]
            }
            UiToHost::ApplyAiResult { action, text } => self.handle_apply_ai_result(&action, text),
            UiToHost::CopyText { text } => {
                if text.is_empty() {
                    Vec::new()
                } else {
                    vec![HostEffect::CopyText {
                        text,
                        toast_message: Some(
                            self.t("已复制到剪贴板", "Copied to clipboard").to_string(),
                        ),
                    }]
                }
            }
            UiToHost::SetScriptsConfig { enabled, folder } => {
                {
                    let settings = self.settings_mut();
                    settings.scripts_enabled = enabled;
                    settings.scripts_folder = folder
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .map(PathBuf::from);
                }
                self.rescan_scripts();
                let mut effects = self.persist_settings();
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects
            }
            UiToHost::RefreshScripts => {
                self.rescan_scripts();
                self.refresh_results();
                let count = self.scripts.entries().len();
                vec![
                    self.state_update_effect(),
                    self.settings_snapshot_effect(),
                    toast_info(if self.is_zh() {
                        format!("已加载 {count} 个脚本")
                    } else {
                        format!("Loaded {count} scripts")
                    }),
                ]
            }
            UiToHost::OpenDataDir => vec![HostEffect::OpenDataDir(self.data_dir.clone())],
            UiToHost::SetMftAcceleration { enabled } => {
                self.settings_mut().mft_acceleration_enabled = enabled;
                self.engine.set_mft_enabled(enabled);
                let mut effects = self.persist_settings();
                effects.push(self.settings_snapshot_effect());
                effects.push(HostEffect::RefreshSettingsProbes);
                effects.push(toast_info(if enabled {
                    self.t(
                        "已启用 NTFS MFT 快速首建（下次建库或重建索引生效，权限不足自动回退常规扫描）",
                        "Enabled NTFS MFT acceleration for next initial build or reindex (auto-falls back without UAC)",
                    )
                } else {
                    self.t(
                        "已禁用 NTFS MFT 快速首建（下次建库或重建索引使用常规扫描）",
                        "Disabled NTFS MFT acceleration (next build or reindex will use standard scan)",
                    )
                }));
                effects
            }
            UiToHost::SetGemmaSemanticEnabled { enabled } => {
                self.settings_mut().gemma_semantic_enabled = enabled;
                self.sync_engine_embedding_config();
                if !enabled {
                    self.cancel_clipboard_backfill();
                }
                let mut effects = self.persist_settings();
                if enabled && let Some(backfill) = self.build_schedule_clipboard_backfill_effect() {
                    effects.push(backfill);
                }
                effects.push(self.settings_snapshot_effect());
                effects.push(HostEffect::RefreshSettingsProbes);
                effects.push(toast_info(if enabled {
                    self.t(
                        "已启用本地 EmbeddingGemma 2 语义搜索",
                        "Enabled local EmbeddingGemma 2 semantic search",
                    )
                } else {
                    self.t("已禁用本地语义搜索", "Disabled local semantic search")
                }));
                effects
            }
            UiToHost::RefreshGemmaStatus => {
                vec![
                    self.settings_snapshot_effect(),
                    HostEffect::RefreshSettingsProbes,
                ]
            }
            UiToHost::DownloadGemmaAssets { include_projector } => {
                if self.gemma_uninstalling {
                    return vec![toast_info(
                        crate::i18n::t(self.locale(), "gemma.uninstalling_status").to_string(),
                    )];
                }
                if self.gemma_downloading {
                    return vec![toast_info(self.t(
                        "EmbeddingGemma 2 模型正在下载中",
                        "EmbeddingGemma 2 download already in progress",
                    ))];
                }
                self.gemma_downloading = true;
                self.gemma_progress_pct = Some(0);
                self.gemma_status_msg = Some(
                    self.t(
                        "正在开始下载 EmbeddingGemma 2…",
                        "Starting EmbeddingGemma 2 download...",
                    )
                    .to_string(),
                );
                self.gemma_cancel = Arc::new(AtomicBool::new(false));
                let cancel = Arc::clone(&self.gemma_cancel);
                vec![
                    self.settings_snapshot_effect(),
                    HostEffect::StartGemmaDownload {
                        include_projector,
                        mirror: self.settings.effective_gemma_mirror().to_string(),
                        cancel,
                    },
                ]
            }
            UiToHost::CancelGemmaDownload => {
                self.gemma_cancel.store(true, Ordering::Release);
                if self.gemma_downloading {
                    self.gemma_status_msg = Some(
                        self.t("正在取消下载…", "Cancelling download...")
                            .to_string(),
                    );
                }
                vec![self.settings_snapshot_effect()]
            }
            UiToHost::DeleteGemmaAssets { target } => {
                if self.gemma_uninstalling {
                    return Vec::new();
                }
                if self.gemma_downloading {
                    return vec![toast_info(
                        crate::i18n::t(self.locale(), "gemma.uninstall_busy_download").to_string(),
                    )];
                }
                self.gemma_uninstalling = true;
                self.gemma_status_msg =
                    Some(crate::i18n::t(self.locale(), "gemma.uninstalling_status").to_string());
                vec![
                    self.settings_snapshot_effect(),
                    HostEffect::DeleteGemmaAssets {
                        target,
                        gemma_home: self.gemma_home_dir(),
                    },
                ]
            }
            UiToHost::TriggerGemmaIndex => {
                if self.gemma_uninstalling {
                    return vec![toast_info(
                        crate::i18n::t(self.locale(), "gemma.uninstalling_status").to_string(),
                    )];
                }
                if self.gemma_indexing {
                    return vec![toast_info(self.t(
                        "语义索引正在建立中",
                        "Semantic indexing already in progress",
                    ))];
                }
                self.gemma_indexing = true;
                self.gemma_status_msg = Some(
                    if self.settings.embedding_backend == "local_openai" {
                        self.t(
                            "正在通过本地 OpenAI 服务建立语义索引…",
                            "Indexing semantic embeddings via local OpenAI...",
                        )
                    } else {
                        self.t(
                            "正在校验 EmbeddingGemma 2 模型文件并建立索引…",
                            "Verifying EmbeddingGemma 2 assets and indexing...",
                        )
                    }
                    .to_string(),
                );
                vec![
                    self.settings_snapshot_effect(),
                    HostEffect::TriggerGemmaIndex,
                ]
            }
            UiToHost::OpenGemmaDir => vec![HostEffect::OpenGemmaDir(self.gemma_home_dir())],
            UiToHost::SetEmbeddingConfig {
                backend,
                local_openai_url,
                local_openai_model,
                gemma_mirror,
            } => {
                let prev_url = self.settings.local_openai_url.clone();
                let prev_model = self.settings.local_openai_model.clone();
                self.settings_mut().set_embedding_config(
                    &backend,
                    &local_openai_url,
                    &local_openai_model,
                    &gemma_mirror,
                );
                if self.settings.local_openai_url != prev_url
                    || self.settings.local_openai_model != prev_model
                {
                    self.local_openai_test_result = None;
                }
                self.sync_engine_embedding_config();
                self.refresh_gemma_cache();
                self.cancel_clipboard_backfill();
                let mut effects = self.persist_settings();
                if self.settings.gemma_semantic_enabled
                    && let Some(backfill) = self.build_schedule_clipboard_backfill_effect()
                {
                    effects.push(backfill);
                }
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(
                    self.t("已更新语义模型设置", "Updated embedding settings"),
                ));
                effects
            }
            UiToHost::TestLocalOpenAiEmbedding { url, model } => {
                self.local_openai_test_result = Some(
                    self.t(
                        "正在测试本地 Embedding 服务…",
                        "Testing local embedding endpoint...",
                    )
                    .to_string(),
                );
                vec![
                    self.settings_snapshot_effect(),
                    HostEffect::TestLocalOpenAiEmbedding { url, model },
                ]
            }
            UiToHost::SetAllowLanHttp { enabled } => {
                if self.settings.allow_lan_http != enabled {
                    self.settings_mut().allow_lan_http = enabled;
                    self.local_openai_test_result = None;
                    self.sync_engine_embedding_config();
                    self.refresh_gemma_cache();
                }
                let mut effects = self.persist_settings();
                effects.push(self.settings_snapshot_effect());
                effects
            }
            UiToHost::ImportOfflineGemmaFile => {
                if self.gemma_uninstalling {
                    return vec![toast_info(
                        crate::i18n::t(self.locale(), "gemma.uninstalling_status").to_string(),
                    )];
                }
                if self.gemma_downloading {
                    return vec![toast_info(self.t(
                        "EmbeddingGemma 2 模型正在下载中",
                        "EmbeddingGemma 2 download already in progress",
                    ))];
                }
                vec![HostEffect::PickOfflineGemmaFile]
            }
            UiToHost::SetAutoCheckUpdates { enabled } => {
                self.settings_mut().auto_check_updates = enabled;
                let mut effects = self.persist_settings();
                self.push_settings_snapshot_into(&mut effects);
                effects
            }
            UiToHost::SetUpdateChannel { channel } => {
                self.settings_mut().update_channel = channel;
                self.update_status = UpdateStatusView::default();
                self.update_manifest = None;
                let mut effects = self.persist_settings();
                effects.push(self.settings_snapshot_effect());
                let msg = match channel {
                    UpdateChannel::Stable => self.t(
                        "已切换为稳定版更新通道",
                        "Switched to Stable update channel",
                    ),
                    UpdateChannel::Prerelease => self.t(
                        "已切换为预发布版更新通道",
                        "Switched to Pre-release update channel",
                    ),
                };
                effects.push(toast_info(msg));
                effects
            }
            UiToHost::CheckForUpdates => {
                if self.update_status.state == "checking"
                    || self.update_status.state == "downloading"
                {
                    return vec![self.settings_snapshot_effect()];
                }
                self.update_status.state = "checking".to_string();
                self.update_status.error = None;
                vec![self.settings_snapshot_effect(), HostEffect::CheckForUpdates]
            }
            UiToHost::DownloadVerifiedUpdate => {
                if self.update_status.state == "downloading" {
                    return vec![toast_info(
                        self.t("正在下载更新中", "Update download already in progress"),
                    )];
                }
                let Some(manifest) = self.update_manifest.clone() else {
                    return vec![toast_error(self.t(
                        "请先检查更新后再下载安装包",
                        "Check for updates first before downloading",
                    ))];
                };
                let (artifact_kind, scoped_manifest) =
                    match crate::updater::manifest_for_artifact_mode(
                        &manifest,
                        crate::paths::is_portable(),
                    ) {
                        Ok(pair) => pair,
                        Err(err) => {
                            let msg = crate::updater::localize_updater_error(
                                &err.to_string(),
                                self.is_zh(),
                            );
                            self.update_status.state = "error".to_string();
                            self.update_status.error = Some(msg.clone());
                            return vec![self.settings_snapshot_effect(), toast_error(msg)];
                        }
                    };
                self.update_status.state = "downloading".to_string();
                self.update_status.error = None;
                self.update_status.sha256_verified = false;
                self.update_status.installer_path = None;
                self.update_status.artifact_kind = Some(artifact_kind.as_str().to_string());
                self.update_cancel = Arc::new(AtomicBool::new(false));
                vec![
                    self.settings_snapshot_effect(),
                    HostEffect::DownloadVerifiedUpdate {
                        manifest: scoped_manifest,
                        dest_dir: self.data_dir.join("Updates"),
                        cancel: Arc::clone(&self.update_cancel),
                    },
                ]
            }
            UiToHost::OpenReleasesPage => {
                vec![HostEffect::OpenUrl(RELEASES_PAGE_URL.to_string())]
            }
            UiToHost::LaunchVerifiedUpdate => {
                let Some(path) = self.update_status.installer_path.clone() else {
                    return vec![toast_error(self.t(
                        "请先下载并校验更新安装包",
                        "Download and verify an update installer first",
                    ))];
                };
                let Some(expected_sha256) = self.update_status.expected_sha256.clone() else {
                    return vec![toast_error(self.t(
                        "缺少安装包校验 SHA-256",
                        "Missing expected SHA-256 for installer",
                    ))];
                };
                if !self.update_status.sha256_verified {
                    return vec![toast_error(self.t(
                        "安装包 SHA-256 尚未校验通过",
                        "Installer SHA-256 has not been verified",
                    ))];
                }
                if crate::paths::is_portable()
                    || self.update_status.artifact_kind.as_deref() == Some("portable_zip")
                {
                    let install_dir = std::env::current_exe()
                        .ok()
                        .and_then(|p| p.parent().map(Path::to_path_buf))
                        .unwrap_or_else(|| self.data_dir.clone());
                    return vec![HostEffect::ApplyPortableUpdate {
                        zip_path: PathBuf::from(path),
                        install_dir,
                        expected_sha256,
                    }];
                }
                vec![HostEffect::LaunchVerifiedUpdate {
                    path: PathBuf::from(path),
                    expected_sha256,
                }]
            }
            UiToHost::SetExplorerQuicklookEnabled { enabled } => {
                self.settings_mut().explorer_quicklook_enabled = enabled;
                let hook_needed = enabled || self.settings.explorer_fayt_enabled;
                let mut effects = self.persist_settings();
                effects.push(HostEffect::SyncQuickLookHook(hook_needed));
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(if enabled {
                    self.t(
                        "已启用资源管理器空格快速预览",
                        "Enabled Explorer Quick Look",
                    )
                } else {
                    self.t(
                        "已禁用资源管理器空格快速预览",
                        "Disabled Explorer Quick Look",
                    )
                }));
                effects
            }
            UiToHost::SetExplorerFaytEnabled { enabled } => {
                self.settings_mut().explorer_fayt_enabled = enabled;
                let hook_needed = self.settings.explorer_quicklook_enabled || enabled;
                let mut effects = self.persist_settings();
                effects.push(HostEffect::SyncQuickLookHook(hook_needed));
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(if enabled {
                    self.t(
                        "已启用资源管理器直接打字搜索",
                        "Enabled Explorer Find-As-You-Type",
                    )
                } else {
                    self.t(
                        "已禁用资源管理器直接打字搜索",
                        "Disabled Explorer Find-As-You-Type",
                    )
                }));
                effects
            }
            UiToHost::SetPanelLayout {
                density,
                custom_width,
            } => {
                self.settings_mut().set_panel_layout(density, custom_width);
                let mut effects = self.persist_settings();
                effects.push(self.state_update_effect());
                effects.push(HostEffect::ResizePanel);
                effects.push(self.settings_snapshot_effect());
                effects
            }
            UiToHost::SetTranslationPromptConfig {
                style,
                custom_prompt,
            } => {
                self.settings_mut()
                    .set_translation_prompt_config(style, &custom_prompt);
                let mut effects = self.persist_settings();
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(self.t(
                    "已更新翻译风格与提示词",
                    "Updated translation style and prompt",
                )));
                effects
            }
            UiToHost::AddFolderToIndex { path } => {
                let trimmed = crate::explorer_fayt::strip_win_verbatim_prefix(path.trim());
                if trimmed.is_empty() {
                    return Vec::new();
                }
                let target_path = Path::new(trimmed);
                if !crate::explorer_fayt::is_verified_local_directory(target_path) {
                    return vec![toast_error(self.t(
                        "该目录无效或不可加入本地索引",
                        "Folder is invalid or cannot be added to the local index",
                    ))];
                }
                let mut scope = self.engine.cached_scope_view();
                let already_in_roots = scope.roots.iter().any(|existing| {
                    crate::explorer_fayt::paths_equal_dir(Path::new(existing), target_path)
                });
                if !already_in_roots {
                    scope.roots.push(trimmed.to_string());
                }
                if !scope.allow.is_empty() {
                    let already_in_allow = scope.allow.iter().any(|existing| {
                        crate::explorer_fayt::paths_equal_dir(Path::new(existing), target_path)
                    });
                    if !already_in_allow {
                        scope.allow.push(trimmed.to_string());
                    }
                }
                scope.deny.retain(|existing| {
                    !crate::explorer_fayt::paths_equal_dir(Path::new(existing), target_path)
                });
                if let Err(err_msg) = crate::engine::validate_scope_view(&scope, self.is_zh()) {
                    return vec![toast_error(err_msg)];
                }
                // Dismiss the unindexed banner while keeping `fayt_unindexed_cache` alive so
                // continued typing stays responsive until the background reindex completes.
                self.fayt_unindexed_folder = None;
                vec![
                    HostEffect::ApplyIndexScope(scope),
                    self.state_update_effect(),
                    HostEffect::ResizePanel,
                ]
            }
            UiToHost::SetIndexingPaused { paused } => {
                self.engine.set_indexing_paused(paused);
                let mut effects = vec![
                    self.state_update_effect(),
                    self.settings_snapshot_effect(),
                    toast_info(if paused {
                        self.t("已暂停后台索引", "Paused background indexing")
                    } else {
                        self.t("已恢复后台索引", "Resumed background indexing")
                    }),
                ];
                if !paused {
                    self.refresh_results();
                    effects[0] = self.state_update_effect();
                }
                effects
            }
            UiToHost::SetFileIndexingEnabled { enabled } => {
                self.settings_mut().file_indexing_enabled = enabled;
                self.engine.set_file_indexing_enabled(enabled);
                let mut effects = self.persist_settings();
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(if enabled {
                    self.t("已启用文件索引", "File indexing enabled")
                } else {
                    self.t(
                        "已关闭文件索引并释放索引内存",
                        "File indexing disabled and index memory released",
                    )
                }));
                effects
            }
            UiToHost::SetAllowHeavyOnBattery { allow } => {
                self.engine.set_allow_heavy_on_battery(allow);
                vec![self.state_update_effect(), self.settings_snapshot_effect()]
            }
            UiToHost::RestartWatcher => {
                self.engine.restart_watcher();
                vec![
                    self.state_update_effect(),
                    self.settings_snapshot_effect(),
                    toast_info(self.t("正在重启文件监听服务…", "Restarting file watcher...")),
                ]
            }
            UiToHost::RequestContentScopePreview { scope } => {
                vec![HostEffect::RequestContentScopePreview(scope)]
            }
            UiToHost::SubmitScriptArgument {
                script_id,
                argument,
            } => self.handle_submit_script_argument(&script_id, argument),
            UiToHost::StartPanelDrag => vec![HostEffect::StartPanelDrag],
            UiToHost::ResetPanelPosition => vec![HostEffect::ResetPanelPosition],
            UiToHost::StartFileDrag {
                index,
                expected_id,
                results_gen,
                paths,
            } => self.handle_start_file_drag(index, expected_id, results_gen, paths),
            UiToHost::SaveCustomQuicklink {
                id,
                name,
                keyword,
                url_template,
                pinned,
            } => self.handle_save_custom_quicklink(id, name, keyword, url_template, pinned),
            UiToHost::DeleteCustomQuicklink { id } => self.handle_delete_custom_quicklink(&id),
            UiToHost::ToggleCustomQuicklinkPin { id } => {
                self.handle_toggle_custom_quicklink_pin(&id)
            }
            UiToHost::UnpinApp { path } => self.handle_unpin_app(&path),
            UiToHost::OpenAgentWindow { initial_prompt } => {
                self.dismiss_transient_state();
                vec![
                    HostEffect::HidePanel,
                    HostEffect::OpenAgentWindow {
                        select_session_id: None,
                        initial_prompt,
                        draft_prompt: None,
                        attached_files: Vec::new(),
                    },
                ]
            }
            UiToHost::AskAgentWithFiles { paths, prompt } => {
                let mut deduped: Vec<String> = Vec::new();
                let mut seen = HashSet::new();
                for raw in paths {
                    let trimmed = raw.trim();
                    if !trimmed.is_empty() && seen.insert(trimmed.to_ascii_lowercase()) {
                        if deduped.len() >= crate::drag_drop::MAX_AGENT_FILES {
                            return vec![toast_error(crate::i18n::t(
                                self.locale(),
                                "agent.attachment_limit",
                            ))];
                        }
                        deduped.push(trimmed.to_string());
                    }
                }
                if deduped.is_empty() {
                    return vec![toast_error(
                        self.t("请先选择至少一个文件", "Select at least one file first"),
                    )];
                }
                let clean_prompt = prompt
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                if clean_prompt.is_some() {
                    let Some(verified) = crate::drag_drop::validate_agent_turn_files(deduped)
                    else {
                        return vec![toast_error(crate::i18n::t(
                            self.locale(),
                            "agent.attachment_unavailable",
                        ))];
                    };
                    deduped = verified;
                }
                let draft = if clean_prompt.is_none() {
                    let refs = deduped
                        .iter()
                        .map(|p| {
                            let name = p
                                .rsplit(['\\', '/'])
                                .find(|seg| !seg.is_empty())
                                .unwrap_or(p.as_str());
                            format!("@{name}")
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    Some(format!("{refs}\n\n"))
                } else {
                    None
                };
                self.pending_agent_draft_prompt = draft.clone();
                self.pending_agent_attached_files = if clean_prompt.is_none() {
                    deduped.clone()
                } else {
                    Vec::new()
                };
                self.dismiss_transient_state();
                vec![
                    HostEffect::HidePanel,
                    HostEffect::OpenAgentWindow {
                        select_session_id: None,
                        initial_prompt: clean_prompt,
                        draft_prompt: draft,
                        attached_files: deduped,
                    },
                ]
            }
            UiToHost::CompleteOnboarding {
                content_folders,
                ai_preset,
            } => {
                self.quick_tour_open = false;
                self.settings_mut().onboarding_completed = true;
                let mut scope = self.engine.cached_scope_view();
                let mut scope_changed = false;
                for folder in content_folders {
                    let trimmed = folder.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let home = lumen::agent::policy::user_home_dir();
                    let resolved = if trimmed.eq_ignore_ascii_case("documents") {
                        home.as_ref().map(|h| h.join("Documents"))
                    } else if trimmed.eq_ignore_ascii_case("desktop") {
                        home.as_ref().map(|h| h.join("Desktop"))
                    } else {
                        let p = PathBuf::from(trimmed);
                        p.is_dir().then_some(p)
                    };
                    if let Some(path) = resolved
                        && path.is_dir()
                    {
                        let s = path.to_string_lossy().into_owned();
                        if !scope
                            .content_roots
                            .iter()
                            .any(|existing| existing.eq_ignore_ascii_case(&s))
                        {
                            scope.content_roots.push(s);
                            scope_changed = true;
                        }
                    }
                }
                if let Some(preset) = ai_preset.as_deref().map(str::trim)
                    && self.settings.ai_providers.is_empty()
                {
                    let provider = match preset {
                        "ollama" => Some(crate::settings::AiProviderConfig {
                            id: "onboarding-ollama".to_string(),
                            name: "Ollama (Local)".to_string(),
                            base_url: "http://127.0.0.1:11434/v1".to_string(),
                            model: "qwen2.5:7b".to_string(),
                            api_format: "openai_chat".to_string(),
                        }),
                        "omlx" => Some(crate::settings::AiProviderConfig {
                            id: "onboarding-omlx".to_string(),
                            name: "oMLX (Local)".to_string(),
                            base_url: "http://127.0.0.1:8000/v1".to_string(),
                            model: "default".to_string(),
                            api_format: "openai_chat".to_string(),
                        }),
                        _ => None,
                    };
                    if let Some(cfg) = provider {
                        let settings = self.settings_mut();
                        settings.active_ai_provider_id = Some(cfg.id.clone());
                        settings.ai_providers.push(cfg);
                    }
                }
                let mut effects = self.persist_settings();
                if scope_changed {
                    effects.push(HostEffect::ApplyIndexScope(scope));
                }
                effects.push(self.state_update_effect());
                effects.push(HostEffect::ResizePanel);
                self.push_settings_snapshot_into(&mut effects);
                effects
            }
            UiToHost::OpenQuickTour => {
                self.dismiss_transient_state();
                self.quick_tour_open = true;
                self.refresh_results();
                vec![
                    HostEffect::ShowPanel,
                    self.state_update_effect(),
                    HostEffect::SendToUi(HostToUi::ShowQuickTour),
                    HostEffect::ResizePanel,
                ]
            }
            UiToHost::PromoteQaToAgent => {
                let mut select_sid = None;
                if let Some(snap) = self.last_transient_qa.take()
                    && let Ok(rt) = self.ensure_agent_runtime()
                    && let Ok(detail) = rt.store().promote_transient_turn(&snap)
                {
                    select_sid = Some(detail.session.id);
                }
                self.pending_agent_session_id = select_sid.clone();
                self.dismiss_transient_state();
                vec![
                    HostEffect::HidePanel,
                    HostEffect::OpenAgentWindow {
                        select_session_id: select_sid,
                        initial_prompt: None,
                        draft_prompt: None,
                        attached_files: Vec::new(),
                    },
                ]
            }
            UiToHost::AgentWindowReady => {
                vec![HostEffect::SendToAgent(self.take_agent_init_state())]
            }
            UiToHost::AgentRpc {
                request_id,
                payload_json,
            } => match self.ensure_agent_runtime() {
                Ok(rt) => match rt.handle_rpc_json(&payload_json) {
                    Ok(val) => vec![HostEffect::SendToAgent(HostToUi::AgentRpcReply {
                        request_id,
                        result_json: Some(val.to_string()),
                        error: None,
                    })],
                    Err(err) => vec![HostEffect::SendToAgent(HostToUi::AgentRpcReply {
                        request_id,
                        result_json: None,
                        error: Some(err.to_string()),
                    })],
                },
                Err(err) => vec![HostEffect::SendToAgent(HostToUi::AgentRpcReply {
                    request_id,
                    result_json: None,
                    error: Some(err.to_string()),
                })],
            },
            UiToHost::AgentStartRun {
                request_id,
                session_id,
                prompt,
                workspace_dir,
                active_skill,
                attached_files,
            } => {
                let Some(attached_files) =
                    crate::drag_drop::validate_agent_turn_files(attached_files)
                else {
                    let event_json = serde_json::json!({
                        "type": "error",
                        "run_id": "",
                        "session_id": session_id,
                        "code": "attachment_unavailable",
                        "message": crate::i18n::t(self.locale(), "agent.attachment_unavailable"),
                    })
                    .to_string();
                    return vec![HostEffect::SendToAgent(HostToUi::AgentEvent {
                        request_id: Some(request_id),
                        event_json,
                    })];
                };
                vec![HostEffect::StartAgentWorkspaceRun {
                    request_id,
                    session_id,
                    prompt,
                    workspace_dir,
                    active_skill,
                    attached_files,
                }]
            }
            UiToHost::AgentSearchFiles {
                request_id,
                query,
                limit,
            } => {
                let query = query.trim();
                if query.is_empty() || query.chars().take(65).count() > 64 {
                    return vec![HostEffect::SendToAgent(HostToUi::AgentSearchFilesResult {
                        request_id,
                        query: String::new(),
                        hits: Vec::new(),
                    })];
                }
                vec![HostEffect::SearchAgentFiles(AgentFileSearch {
                    request_id,
                    query: query.to_owned(),
                    limit: limit.unwrap_or(6).clamp(1, 6),
                })]
            }
            UiToHost::AgentDropFiles { draft_id, paths } => {
                let (accepted, rejected) = crate::drag_drop::validate_agent_dropped_files(&paths);
                vec![HostEffect::SendToAgent(HostToUi::AgentDroppedFiles {
                    draft_id,
                    accepted,
                    rejected,
                })]
            }
            UiToHost::AgentApprove {
                run_id,
                approval_id,
                decision,
                note,
            } => {
                if let Ok(rt) = self.ensure_agent_runtime() {
                    let kind = match decision.as_str() {
                        "allow_once" => lumen::agent::types::ApprovalDecisionKind::AllowOnce,
                        "allow_session" => lumen::agent::types::ApprovalDecisionKind::AllowSession,
                        "ran_in_terminal" => {
                            lumen::agent::types::ApprovalDecisionKind::RanInTerminal
                        }
                        _ => lumen::agent::types::ApprovalDecisionKind::Deny,
                    };
                    let _ = rt.submit_approval(&lumen::agent::types::ApprovalSubmission {
                        run_id,
                        approval_id,
                        decision: kind,
                        note,
                    });
                }
                Vec::new()
            }
            UiToHost::AgentCancel { run_id } => {
                if let Ok(rt) = self.ensure_agent_runtime() {
                    let _ = rt.cancel_run(&run_id);
                }
                Vec::new()
            }
            UiToHost::AgentPickWorkspace => vec![HostEffect::PickAgentWorkspaceFolder],
            UiToHost::AgentSetApprovalPolicy { policy } => {
                self.settings_mut().agent_approval_policy =
                    crate::settings::normalize_agent_approval_policy(&policy).to_string();
                self.persist_settings()
            }
            UiToHost::AgentSetThinkingLevel { level } => {
                self.settings_mut().agent_thinking_level =
                    crate::settings::normalize_agent_thinking_level(&level).to_string();
                self.persist_settings()
            }
            UiToHost::AgentSelectModel {
                provider_id,
                model_override,
            } => {
                {
                    let settings = self.settings_mut();
                    settings.agent_provider_id = provider_id
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    settings.agent_model_override = model_override
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                }
                self.persist_settings()
            }
            UiToHost::AgentOpenTerminal { command, cwd } => {
                vec![HostEffect::LaunchAgentTerminal { command, cwd }]
            }
        }
    }

    pub(super) fn take_agent_init_state(&mut self) -> HostToUi {
        let select_session_id = self.pending_agent_session_id.take();
        let draft_prompt = self.pending_agent_draft_prompt.take();
        let attached_files = std::mem::take(&mut self.pending_agent_attached_files);
        let ws = self
            .scope_stack
            .last()
            .map(|s| s.path.clone())
            .or_else(|| {
                lumen::agent::policy::user_home_dir().map(|p| p.to_string_lossy().into_owned())
            })
            .unwrap_or_default();
        let active_id = self.settings.active_ai_provider().map(|p| p.id.as_str());
        let providers = self
            .settings
            .ai_providers
            .iter()
            .map(|p| TranslationProviderView {
                id: p.id.clone(),
                name: p.name.clone(),
                base_url: p.base_url.clone(),
                model: p.model.clone(),
                api_format: p.resolved_api_format().to_string(),
                has_api_key: self.secrets.has_secret(&ai_provider_secret_key(&p.id)),
                active: active_id == Some(p.id.as_str()),
            })
            .collect();
        HostToUi::AgentInitState {
            dark_mode: self.effective_dark_mode(),
            locale: self.locale.clone(),
            workspace_dir: ws,
            approval_policy: crate::settings::normalize_agent_approval_policy(
                &self.settings.agent_approval_policy,
            )
            .to_string(),
            thinking_level: crate::settings::normalize_agent_thinking_level(
                &self.settings.agent_thinking_level,
            )
            .to_string(),
            providers,
            selected_provider_id: self
                .settings
                .agent_provider_id
                .clone()
                .or_else(|| active_id.map(str::to_owned)),
            selected_model_override: self.settings.agent_model_override.clone(),
            select_session_id,
            backdrop_active: self.agent_backdrop_active,
            draft_prompt,
            attached_files,
        }
    }

    /// Lazily initializes the shared Rust Pi-style Agent runtime backed by `<data_dir>/agent/agent.db`.
    pub fn ensure_agent_runtime(&mut self) -> anyhow::Result<Arc<lumen::agent::AgentRuntime>> {
        if let Some(rt) = &self.agent_runtime {
            return Ok(Arc::clone(rt));
        }
        let agent_home = self.data_dir.join("agent");
        let agent_db = agent_home.join("agent.db");
        let scripts_dir = self.settings.scripts_folder.as_ref().map(PathBuf::from);
        let runtime = lumen::agent::AgentRuntime::open(lumen::agent::AgentRuntimeConfig {
            agent_db_path: agent_db,
            index_db_path: Some(self.engine.db_path().to_path_buf()),
            agent_home_dir: agent_home,
            scripts_dir,
            remote_transport: Some(Arc::new(crate::agent_window::WinHttpAgentTransport)),
        })?;
        let arc = Arc::new(runtime);
        self.agent_runtime = Some(Arc::clone(&arc));
        Ok(arc)
    }

    pub fn active_agent_provider(&self) -> Option<lumen::agent::types::AgentProviderConfig> {
        let cfg = self
            .settings
            .agent_provider_id
            .as_deref()
            .and_then(|pid| self.settings.ai_providers.iter().find(|p| p.id == pid))
            .or_else(|| self.settings.active_ai_provider())?;
        let secret_key = ai_provider_secret_key(&cfg.id);
        let api_key = self.secrets.get_secret(&secret_key).ok().flatten();
        let model = self
            .settings
            .agent_model_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&cfg.model)
            .to_string();
        Some(lumen::agent::types::AgentProviderConfig {
            id: cfg.id.clone(),
            name: cfg.name.clone(),
            base_url: cfg.base_url.clone(),
            model,
            api_key,
            api_format: crate::settings::parse_provider_api_format(&cfg.api_format),
            allow_lan_http: self.settings.allow_lan_http,
        })
    }

    pub fn set_last_transient_qa(
        &mut self,
        snap: Option<lumen::agent::types::TransientTurnSnapshot>,
    ) {
        self.last_transient_qa = snap;
    }

    pub fn shutdown_agent_runtime(&mut self) {
        if let Some(rt) = self.agent_runtime.take() {
            rt.cancel_all_and_wait();
        }
    }

    pub(super) fn handle_query_changed(
        &mut self,
        query: String,
        scope_stack: Vec<ScopeBreadcrumb>,
        mode: Option<String>,
        query_gen: u64,
    ) -> Vec<HostEffect> {
        if query_gen > 0 && query_gen < self.client_query_gen {
            return Vec::new();
        }
        if query_gen > 0 {
            self.client_query_gen = query_gen;
        }
        let was_clipboard_mode = self.is_clipboard_panel_mode();
        self.pending_force_query_sync
            .store(false, Ordering::Release);
        self.query = query;
        self.scope_stack = scope_stack;
        self.mode = mode;
        if let Some(origin) = self.explorer_fayt_origin.as_ref()
            && !self.scope_stack.iter().any(|s| {
                crate::explorer_fayt::paths_equal_dir(Path::new(&s.path), &origin.folder_path)
            })
        {
            self.explorer_fayt_origin = None;
            self.fayt_unindexed_folder = None;
            self.fayt_unindexed_cache = None;
            self.fayt_walk_cancel.store(true, Ordering::Release);
        }
        self.reset_image_search_pagination();
        self.ai_card_open = false;
        self.script_card_open = false;
        if !self.query.trim().is_empty() || !self.scope_stack.is_empty() {
            self.quick_tour_open = false;
        }
        let mut effects = Vec::new();
        if matches!(self.overlay, OverlayState::ContextMenu { .. }) {
            self.overlay = OverlayState::None;
            self.context_items.clear();
            self.context_menu_dialog = None;
            effects.push(HostEffect::SendToUi(HostToUi::ContextMenuUpdate {
                open: false,
                items: Vec::new(),
            }));
        }
        let search_gen = self.next_search_gen();
        if self.is_clipboard_panel_mode() {
            self.invalidate_clipboard_enriched_hits();
        } else {
            if self.clipboard_filter != lumen_domain::clipboard_search::ClipboardKindFilter::All
                || self.clipboard_sort != lumen_domain::SearchSort::Relevance
                || !self.clipboard_enriched_hits.is_empty()
            {
                self.reset_clipboard_search_state();
            }
            if self.query.trim().is_empty() && self.scope_stack.is_empty() {
                self.file_sort = lumen_domain::SearchSort::Relevance;
            }
        }
        self.file_sort_menu_open = false;
        self.refresh_results_with_options(true, true);
        self.selected_index = 0;

        if matches!(self.overlay, OverlayState::InlinePreview { .. }) {
            effects.extend(self.refresh_inline_preview_for_selection());
        } else {
            self.cancel_preview_render();
        }
        if let Some(enriched) = self.build_schedule_clipboard_enriched_search_effect() {
            effects.push(enriched);
        }
        if !was_clipboard_mode
            && self.is_clipboard_panel_mode()
            && let Some(backfill) = self.build_schedule_clipboard_backfill_effect()
        {
            effects.push(backfill);
        }
        if let Some(async_effect) = self.build_schedule_async_search_effect(search_gen) {
            effects.push(async_effect);
        }
        effects.push(self.results_update_effect());
        effects.push(HostEffect::ResizePanel);
        effects
    }

    pub(super) fn handle_load_more_images(&mut self, query: Option<String>) -> Vec<HostEffect> {
        if let Some(ref req_query) = query
            && req_query != &self.query
        {
            return Vec::new();
        }
        if !self.is_active_image_search_query() || self.image_search_loading_more {
            return Vec::new();
        }
        let Some(next_limit) = crate::search::next_image_search_limit(self.image_search_limit)
        else {
            return Vec::new();
        };
        self.image_search_limit = next_limit;
        self.image_search_loading_more = true;
        let search_gen = self.next_search_gen();
        self.build_schedule_async_search_effect(search_gen)
            .into_iter()
            .collect()
    }

    pub(super) fn build_schedule_async_search_effect(&self, generation: u64) -> Option<HostEffect> {
        if self.is_clipboard_panel_mode() {
            return None;
        }
        let state = QueryState {
            query: self.query.clone(),
            scope_stack: self.scope_stack.clone(),
            mode: self.mode.clone(),
        };
        let has_missing_icons = self.results.iter().any(|row| {
            row.icon_data_uri.is_none()
                && matches!(
                    row.kind,
                    ResultKind::File | ResultKind::QuickSwitchFolder | ResultKind::App
                )
        });
        let has_lane2_work = crate::search::plan_lane2_query_with_sort(
            &state,
            self.file_sort,
            &self.settings,
            self.captured_context.as_deref(),
        )
        .is_some();
        if !has_missing_icons && !has_lane2_work {
            return None;
        }
        Some(HostEffect::ScheduleAsyncSearch {
            generation,
            state,
            file_sort: self.file_sort,
            lane1_rows: self.results.clone(),
            settings: Arc::clone(&self.settings),
            captured_context: self.captured_context.as_ref().map(Arc::clone),
            locale: self.locale.clone(),
            frecency: Arc::clone(&self.frecency),
            now_ms: current_unix_ms(),
        })
    }

    /// Processes a background Lane 2 search or icon-hydration event on the UI thread,
    /// discarding any event whose `generation` no longer matches `self.search_gen`.
    pub fn handle_search_worker_event(&mut self, event: SearchWorkerEvent) -> Vec<HostEffect> {
        let current_gen = self.search_gen.load(Ordering::Acquire);
        match event {
            SearchWorkerEvent::IconsPatched { generation, icons } => {
                if generation != current_gen || icons.is_empty() {
                    return Vec::new();
                }
                let mut applied = Vec::new();
                for (row_id, uri) in icons {
                    let mut matched = false;
                    for row in &mut self.results {
                        if row.id == row_id {
                            row.icon_data_uri = Some(uri.clone());
                            matched = true;
                        }
                    }
                    if matched {
                        applied.push((row_id, uri));
                    }
                }
                if applied.is_empty() {
                    Vec::new()
                } else {
                    vec![HostEffect::SendToUi(HostToUi::IconsPatched {
                        icons: applied,
                    })]
                }
            }
            SearchWorkerEvent::ResultsReady {
                generation,
                mut rows,
                diagnostic,
            } => {
                if generation != current_gen {
                    return Vec::new();
                }
                let was_loading_more_images = self.image_search_loading_more;
                self.image_search_loading_more = false;
                if self.is_active_image_search_query() {
                    let image_file_hits =
                        rows.iter().filter(|r| r.kind == ResultKind::File).count();
                    self.has_more_images = crate::search::has_more_image_results(
                        image_file_hits,
                        self.image_search_limit,
                    );
                    if was_loading_more_images {
                        self.pending_preserve_scroll.set(true);
                    }
                } else {
                    self.has_more_images = false;
                    self.pending_preserve_scroll.set(false);
                }
                for row in &mut rows {
                    if row.icon_data_uri.is_none()
                        && let Some(existing) = self
                            .results
                            .iter()
                            .find(|r| r.id == row.id && r.icon_data_uri.is_some())
                    {
                        row.icon_data_uri = existing.icon_data_uri.clone();
                    }
                }
                let prev_selected_id = self.results.get(self.selected_index).map(|r| r.id.clone());
                self.results = rows;
                self.search_diagnostic = diagnostic;
                self.bump_results_gen();
                if self.results.is_empty() {
                    self.selected_index = 0;
                } else if self.selected_index > 0
                    && let Some(prev_id) = prev_selected_id
                    && let Some(relocated) = self.results.iter().position(|r| r.id == prev_id)
                {
                    self.selected_index = relocated;
                } else if self.selected_index >= self.results.len() {
                    self.selected_index = self.results.len() - 1;
                }
                let mut effects = Vec::new();
                if matches!(self.overlay, OverlayState::InlinePreview { .. }) {
                    effects.extend(self.refresh_inline_preview_for_selection());
                }
                effects.push(self.results_update_effect());
                effects.push(HostEffect::ResizePanel);
                effects
            }
        }
    }

    pub(super) fn record_frecency_key(&mut self, key: &str) {
        if key.trim().is_empty() {
            return;
        }
        let frecency = self.frecency_mut();
        frecency.record_activation(key, current_unix_ms());
        let _ = frecency.save();
    }

    pub(super) fn record_frecency_for_row(&mut self, row: &ResultRow) {
        if let Some(key) = frecency_key_for_row(row) {
            let frecency = self.frecency_mut();
            frecency.record_activation(key, current_unix_ms());
            let _ = frecency.save();
        }
    }

    pub(super) fn handle_move_selection(&mut self, delta: i32) -> Vec<HostEffect> {
        if !self.results.is_empty() && delta != 0 {
            let len = self.results.len();
            let next = if delta == 1 {
                (self.selected_index + 1) % len
            } else if delta == -1 {
                (self.selected_index + len - 1) % len
            } else {
                let max_idx = len as isize - 1;
                (self.selected_index as isize + delta as isize).clamp(0, max_idx) as usize
            };
            self.selected_index = next;
        }
        let mut effects = Vec::new();
        if matches!(self.overlay, OverlayState::InlinePreview { .. }) {
            effects.extend(self.refresh_inline_preview_for_selection());
        } else if self.floating_preview_open {
            if let Some(path) = self.selected_preview_path() {
                self.preview_sheet_index = 0;
                self.preview_pdf_page = 0;
                effects.extend(self.open_floating_preview_with_debounce(path, false, false, 75));
            } else {
                self.cancel_preview_render();
                self.cancel_preview_hydration();
                self.reset_preview_session();
                effects.push(HostEffect::HideFloatingPreview);
            }
        }
        if self.is_clipboard_panel_mode()
            && let Some(row) = self.results.get(self.selected_index)
            && row.kind == ResultKind::ClipboardItem
        {
            let safe_id: String = row
                .id
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .collect();
            let token = format!("res/cb-{safe_id}");
            let already_cached = !safe_id.is_empty()
                && self
                    .preview_registry
                    .lock()
                    .ok()
                    .is_some_and(|reg| reg.has_entry_or_resident_file(&token));
            if !already_cached
                && let Some(item) = self.clipboard.get_item(&row.id)
                && (item.kind == "image"
                    || (item.kind == "files"
                        && item.paths.len() == 1
                        && clipboard_image_mime_for_path(Path::new(&item.paths[0])).is_some()))
            {
                effects.push(self.results_update_effect());
            }
        }
        effects.push(HostEffect::PushSelectionUpdate(self.selected_index));
        effects
    }

    pub(super) fn handle_activate(
        &mut self,
        index: usize,
        alternate: bool,
        expected_id: Option<String>,
        results_gen: Option<u64>,
    ) -> Vec<HostEffect> {
        let Some(resolved_index) =
            self.resolve_target_row_index(index, expected_id.as_deref(), results_gen)
        else {
            return Vec::new();
        };
        self.selected_index = resolved_index;
        let Some(row) = self.results.get(resolved_index).cloned() else {
            return Vec::new();
        };

        if let Some(dialog) = self.active_dialog.clone()
            && !alternate
            && matches!(row.kind, ResultKind::QuickSwitchFolder | ResultKind::File)
            && let Some(path_str) = row.path.as_deref()
        {
            let is_dir = row_is_directory(&row, path_str);
            self.record_frecency_key(path_str);
            return self.execute_quick_switch_target(dialog, path_str, is_dir);
        }

        if row.kind == ResultKind::QuickSwitchFolder
            && !alternate
            && let Some(path_str) = row.path.as_deref()
        {
            self.record_frecency_key(path_str);
            return self.handle_push_folder_scope(path_str.to_string(), row.title);
        }

        if row.id == "hint:shortcuts" {
            self.dismiss_transient_state();
            return vec![
                HostEffect::HideFloatingPreview,
                HostEffect::HidePanel,
                HostEffect::OpenSettingsWindow(Some("general-keybindings".to_string())),
                HostEffect::RefreshSettingsProbes,
            ];
        }

        let outcome = activate_result_localized(
            &row,
            self.settings.default_file_action,
            alternate,
            self.is_zh(),
        );
        if outcome.is_ok() {
            self.record_frecency_for_row(&row);
        }
        self.apply_action_outcome(outcome)
    }

    pub(super) fn handle_run_quick_action(&mut self, action_id: &str) -> Vec<HostEffect> {
        let Some(row) = self.results.get(self.selected_index).cloned() else {
            return Vec::new();
        };
        if !matches!(
            row.kind,
            ResultKind::File | ResultKind::App | ResultKind::QuickSwitchFolder
        ) {
            return Vec::new();
        }
        let target = row.path.as_deref().unwrap_or(row.title.as_str());
        match action_id.trim() {
            "copy_name" => {
                let text = if row.kind == ResultKind::App && !row.title.trim().is_empty() {
                    row.title.trim().to_string()
                } else {
                    extract_copy_name(target)
                };
                if text.trim().is_empty() {
                    return Vec::new();
                }
                self.apply_action_outcome(Ok(ActionOutcome::CopyText {
                    toast: format_copied_toast(&text, self.is_zh()),
                    text,
                }))
            }
            "copy_path" => self.dispatch_action("copy_path", target),
            _ => Vec::new(),
        }
    }

    pub(super) fn handle_toggle_context_menu(&mut self) -> Vec<HostEffect> {
        if matches!(self.overlay, OverlayState::ContextMenu { .. }) {
            self.overlay = OverlayState::None;
            self.context_items.clear();
            self.context_menu_dialog = None;
            return vec![
                HostEffect::SendToUi(HostToUi::ContextMenuUpdate {
                    open: false,
                    items: Vec::new(),
                }),
                self.state_update_effect(),
                HostEffect::ResizePanel,
            ];
        }
        self.open_context_menu_for_index(self.selected_index)
    }

    pub(super) fn handle_open_context_menu_at(
        &mut self,
        index: usize,
        expected_id: Option<String>,
        results_gen: Option<u64>,
    ) -> Vec<HostEffect> {
        let Some(resolved_index) =
            self.resolve_target_row_index(index, expected_id.as_deref(), results_gen)
        else {
            return Vec::new();
        };
        self.open_context_menu_for_index(resolved_index)
    }

    pub(super) fn open_context_menu_for_index(&mut self, index: usize) -> Vec<HostEffect> {
        let Some(row) = self.results.get(index).cloned() else {
            return Vec::new();
        };
        self.selected_index = index;
        let app_pinned = row.kind == ResultKind::App
            && row
                .path
                .as_deref()
                .is_some_and(|p| self.settings.is_app_pinned(Path::new(p)));
        // A background dialog is an explicit menu target only. It never owns search Enter.
        let (target_dialog, dialog_is_primary) =
            if !matches!(row.kind, ResultKind::File | ResultKind::QuickSwitchFolder) {
                (None, false)
            } else if let Some(dialog) = self.active_dialog.clone() {
                (Some(dialog), true)
            } else {
                (self.dialog_adapter.visible_file_dialog(), false)
            };
        let mut items = build_context_actions_for_locale_with_context(
            &row,
            self.settings.default_file_action,
            self.locale(),
            app_pinned,
            target_dialog.as_ref(),
            dialog_is_primary,
        );
        self.apply_dynamic_context_action_shortcuts(&mut items);
        if self.explorer_fayt_origin.is_some()
            && matches!(row.kind, ResultKind::File | ResultKind::QuickSwitchFolder)
            && row.path.is_some()
        {
            for item in &mut items {
                if item.shortcut.as_deref() == Some("Enter") {
                    item.shortcut = None;
                }
            }
            items.insert(
                0,
                ContextActionItem {
                    id: "locate_in_explorer".to_string(),
                    label: self
                        .t("在当前资源管理器中定位", "Locate in Explorer")
                        .to_string(),
                    shortcut: Some("Enter".to_string()),
                    destructive: false,
                },
            );
        }
        if row.kind == ResultKind::File
            && self.active_dialog.is_none()
            && !crate::search::is_raw_image_command(
                self.query.trim(),
                !self.scope_stack.is_empty(),
                self.mode.as_deref(),
            )
        {
            items.push(build_file_sort_menu_entry_for_locale(
                self.effective_file_sort(),
                self.locale(),
            ));
        } else if row.kind == ResultKind::ClipboardItem {
            items.push(build_clipboard_sort_menu_entry_for_locale(
                self.effective_clipboard_sort(),
                self.locale(),
            ));
        }
        if items.is_empty() {
            self.context_menu_dialog = None;
            return Vec::new();
        }
        self.context_menu_dialog = target_dialog;
        self.overlay = OverlayState::ContextMenu { count: items.len() };
        self.context_items = items.clone();
        vec![
            HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items }),
            self.state_update_effect(),
            HostEffect::ResizePanel,
        ]
    }

    pub(super) fn apply_file_sort(&mut self, sort: lumen_domain::SearchSort) -> Vec<HostEffect> {
        self.file_sort = sort;
        self.file_sort_menu_open = false;
        let (cleaned_query, query_changed) = crate::search::strip_inline_sort_tokens(&self.query);
        if query_changed {
            self.query = cleaned_query;
        }
        self.selected_index = 0;
        let search_gen = self.next_search_gen();
        self.refresh_results_with_options(true, true);
        let mut effects = Vec::new();
        if matches!(self.overlay, OverlayState::InlinePreview { .. }) {
            effects.extend(self.refresh_inline_preview_for_selection());
        } else {
            self.cancel_preview_render();
        }
        if let Some(async_effect) = self.build_schedule_async_search_effect(search_gen) {
            effects.push(async_effect);
        }
        effects.push(self.results_update_effect_with_sync(query_changed));
        effects.push(HostEffect::ResizePanel);
        effects
    }

    pub(super) fn apply_clipboard_sort(
        &mut self,
        sort: lumen_domain::SearchSort,
    ) -> Vec<HostEffect> {
        let ui_sort = match sort {
            lumen_domain::SearchSort::Relevance
            | lumen_domain::SearchSort::TimeDesc
            | lumen_domain::SearchSort::TimeAsc => sort,
            lumen_domain::SearchSort::SizeDesc | lumen_domain::SearchSort::SizeAsc => {
                lumen_domain::SearchSort::Relevance
            }
        };
        self.clipboard_sort = ui_sort;
        let direct_mode = self.mode.as_deref() == Some("clipboard");
        let (cleaned_query, query_changed) =
            strip_clipboard_query_sort_tokens(&self.query, direct_mode);
        if query_changed {
            self.query = cleaned_query;
        }
        self.invalidate_clipboard_enriched_hits();
        self.selected_index = 0;
        self.refresh_results_with_options(true, true);
        let mut effects = Vec::new();
        if let Some(enriched) = self.build_schedule_clipboard_enriched_search_effect() {
            effects.push(enriched);
        }
        effects.push(self.results_update_effect_with_sync(query_changed));
        effects.push(HostEffect::ResizePanel);
        effects
    }

    pub(super) fn handle_run_context_action(
        &mut self,
        action_id: String,
        path: String,
    ) -> Vec<HostEffect> {
        if action_id == "open_in_ai_menu" {
            let tools = crate::ai_tools::discover_installed();
            let items = build_open_in_ai_submenu_for_locale(&tools, self.locale());
            self.overlay = OverlayState::ContextMenu { count: items.len() };
            self.context_items = items.clone();
            return vec![
                HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items }),
                self.state_update_effect(),
                HostEffect::ResizePanel,
            ];
        }
        if action_id == "sort_menu" {
            let items =
                build_file_sort_submenu_for_locale(self.effective_file_sort(), self.locale());
            self.overlay = OverlayState::ContextMenu { count: items.len() };
            self.context_items = items.clone();
            return vec![
                HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items }),
                self.state_update_effect(),
                HostEffect::ResizePanel,
            ];
        }
        if action_id == "clipboard_sort_menu" {
            let items = build_clipboard_sort_submenu_for_locale(
                self.effective_clipboard_sort(),
                self.locale(),
            );
            self.overlay = OverlayState::ContextMenu { count: items.len() };
            self.context_items = items.clone();
            return vec![
                HostEffect::SendToUi(HostToUi::ContextMenuUpdate { open: true, items }),
                self.state_update_effect(),
                HostEffect::ResizePanel,
            ];
        }
        if action_id == "open_in_ai_back" || action_id == "sort_back" {
            return self.open_context_menu_for_index(self.selected_index);
        }

        let menu_dialog = self.context_menu_dialog.take();
        self.overlay = OverlayState::None;
        self.context_items.clear();
        let mut effects = vec![HostEffect::SendToUi(HostToUi::ContextMenuUpdate {
            open: false,
            items: Vec::new(),
        })];

        if let Some(sort_raw) = action_id.strip_prefix("sort_set:") {
            let sort = parse_sort_action_arg(sort_raw).unwrap_or_default();
            effects.extend(self.apply_file_sort(sort));
            return effects;
        }
        if let Some(sort_raw) = action_id.strip_prefix("clipboard_sort_set:") {
            let sort = parse_sort_action_arg(sort_raw).unwrap_or_default();
            effects.extend(self.apply_clipboard_sort(sort));
            return effects;
        }

        if action_id == "locate_in_explorer" {
            self.record_frecency_key(&path);
            let origin = self.explorer_fayt_origin.clone();
            self.dismiss_transient_state();
            if let Some(origin) = origin {
                effects.push(HostEffect::LocateInExplorer { origin, path });
            } else {
                effects.push(HostEffect::PerformShellAction {
                    action_id: "reveal".to_string(),
                    path,
                });
            }
            effects.push(HostEffect::HideFloatingPreview);
            effects.push(HostEffect::HidePanel);
            effects.push(self.state_update_effect());
            return effects;
        }

        if action_id == "fill_active_dialog" {
            // Never retarget a delayed action to a different visible dialog.
            let Some(dialog) = menu_dialog else {
                effects.push(self.state_update_effect());
                effects.push(HostEffect::ResizePanel);
                effects.push(toast_error(crate::i18n::t(
                    self.locale(),
                    "quick_switch.error_dialog_lost",
                )));
                return effects;
            };
            let is_dir = self
                .results
                .get(self.selected_index)
                .filter(|row| row.path.as_deref() == Some(path.as_str()))
                .or_else(|| {
                    self.results
                        .iter()
                        .find(|row| row.path.as_deref() == Some(path.as_str()))
                })
                .map(|row| row_is_directory(row, &path))
                .unwrap_or_else(|| Path::new(&path).is_dir());
            self.record_frecency_key(&path);
            effects.extend(self.execute_quick_switch_target(dialog, &path, is_dir));
            return effects;
        }

        if action_id == "preview" {
            effects.extend(self.open_inline_preview_for_path(path, true));
            effects.push(self.state_update_effect());
            effects.push(HostEffect::ResizePanel);
            return effects;
        }
        if action_id == "scope_into" {
            let name = folder_display_name(&path);
            effects.extend(self.handle_push_folder_scope(path, name));
            return effects;
        }
        if action_id == "search_in_parent" {
            let Some(parent) = Path::new(&path)
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
            else {
                effects.push(self.state_update_effect());
                effects.push(toast_error(
                    self.t("无法确定父目录", "Parent folder unavailable"),
                ));
                return effects;
            };
            let parent_str = parent.to_string_lossy().into_owned();
            let name = folder_display_name(&parent_str);
            effects.extend(self.handle_push_folder_scope(parent_str, name));
            return effects;
        }
        if action_id == "pin_folder" {
            let target_key = quick_switch_dedupe_key(&path);
            if target_key.is_empty() {
                effects.push(self.state_update_effect());
                effects.push(toast_error(
                    self.t("文件夹路径不能为空", "Folder path cannot be empty"),
                ));
                return effects;
            }
            let was_pinned = self
                .settings
                .quick_switch_folders
                .iter()
                .any(|item| item.pinned && quick_switch_dedupe_key(&item.path) == target_key);
            if was_pinned {
                self.settings_mut()
                    .quick_switch_folders
                    .retain(|item| quick_switch_dedupe_key(&item.path) != target_key);
                effects.extend(self.persist_settings());
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(
                    self.t("已取消置顶到快速切换", "Unpinned folder from Quick Switch"),
                ));
            } else if self
                .settings_mut()
                .add_quick_switch_pin(PathBuf::from(&path), None)
            {
                effects.extend(self.persist_settings());
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(
                    self.t("已置顶到快速切换", "Pinned folder for Quick Switch"),
                ));
            } else {
                effects.push(self.state_update_effect());
                effects.push(toast_error(
                    self.t("文件夹路径不能为空", "Folder path cannot be empty"),
                ));
            }
            effects.push(HostEffect::ResizePanel);
            return effects;
        }
        if action_id == "pin_app" || action_id == "unpin_app" {
            let selected_app = self
                .results
                .get(self.selected_index)
                .filter(|r| r.kind == ResultKind::App)
                .cloned();
            let app_path = selected_app
                .as_ref()
                .and_then(|r| r.path.clone())
                .unwrap_or_else(|| path.clone());
            let app_name = selected_app
                .as_ref()
                .map(|r| r.title.clone())
                .unwrap_or_else(|| folder_display_name(&app_path));
            if action_id == "pin_app" {
                if self
                    .settings_mut()
                    .pin_app(&app_name, PathBuf::from(&app_path))
                {
                    effects.extend(self.persist_settings());
                    self.refresh_results();
                    effects.push(self.state_update_effect());
                    effects.push(self.settings_snapshot_effect());
                    effects.push(toast_info(
                        crate::i18n::t(self.locale(), "apps.pinned_toast").to_string(),
                    ));
                }
            } else if self.settings_mut().unpin_app(Path::new(&app_path)) {
                effects.extend(self.persist_settings());
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(
                    crate::i18n::t(self.locale(), "apps.unpinned_toast").to_string(),
                ));
            }
            effects.push(HostEffect::ResizePanel);
            return effects;
        }
        if action_id == "activate_snippet" {
            self.record_frecency_key(&path);
            effects.extend(self.activate_snippet_by_id(&path));
            return effects;
        }
        if action_id == "copy_snippet" {
            let snip_id = if self.snippets.get(&path).is_some() {
                path.clone()
            } else {
                self.results
                    .get(self.selected_index)
                    .filter(|r| r.kind == ResultKind::Snippet)
                    .map(|r| r.id.clone())
                    .unwrap_or(path)
            };
            let Some(snippet) = self.snippets.get(&snip_id).cloned() else {
                effects.push(self.state_update_effect());
                effects.push(toast_error(self.t("未找到该短语", "Snippet not found")));
                return effects;
            };
            let safe_clip = read_safe_clipboard_for_snippet();
            let expanded = expand_template_now(&snippet.content, safe_clip.as_deref());
            let _ = self.snippets.note_used(&snippet.id);
            self.record_frecency_key(&snippet.id);
            self.mark_clipboard_consumed_or_stripped();
            let toast_msg = format_copied_toast(&expanded, self.is_zh());
            effects.push(HostEffect::CopyText {
                text: expanded,
                toast_message: Some(toast_msg),
            });
            effects.push(self.state_update_effect());
            effects.push(self.settings_snapshot_effect());
            effects.push(HostEffect::ResizePanel);
            return effects;
        }
        if action_id == "toggle_snippet_pin" {
            let snip_id = if self.snippets.get(&path).is_some() {
                path.clone()
            } else {
                self.results
                    .get(self.selected_index)
                    .filter(|r| r.kind == ResultKind::Snippet)
                    .map(|r| r.id.clone())
                    .unwrap_or(path)
            };
            match self.snippets.toggle_pin(&snip_id) {
                Ok(Some(pinned)) => {
                    self.refresh_results();
                    let msg = if pinned {
                        self.t("已置顶到首页", "Pinned snippet to home")
                    } else {
                        self.t("已取消首页置顶", "Unpinned snippet from home")
                    };
                    effects.push(self.state_update_effect());
                    effects.push(self.settings_snapshot_effect());
                    effects.push(toast_info(msg));
                    effects.push(HostEffect::ResizePanel);
                }
                Ok(None) => {
                    effects.push(self.state_update_effect());
                    effects.push(toast_error(self.t("未找到该短语", "Snippet not found")));
                }
                Err(err) => {
                    effects.push(self.state_update_effect());
                    effects.push(toast_error(err.to_string()));
                }
            }
            return effects;
        }
        if action_id == "manage_snippets" {
            self.dismiss_transient_state();
            self.pending_snippet_prefill = None;
            effects.extend([
                HostEffect::HideFloatingPreview,
                HostEffect::HidePanel,
                HostEffect::OpenSettingsWindow(Some("snippets".to_string())),
                self.state_update_effect(),
                self.settings_snapshot_effect(),
                HostEffect::RefreshSettingsProbes,
            ]);
            return effects;
        }
        if action_id == "copy_clipboard" {
            let selected_row = self
                .results
                .get(self.selected_index)
                .filter(|r| r.kind == ResultKind::ClipboardItem)
                .cloned();
            let lookup_id = selected_row
                .as_ref()
                .map(|r| r.id.clone())
                .unwrap_or_else(|| path.clone());
            if let Some(item) = self.clipboard.get_item(&lookup_id).cloned() {
                let toast_msg = self
                    .t("已复制到剪贴板", "Copied clipboard entry")
                    .to_string();
                self.mark_clipboard_consumed_or_stripped();
                if item.kind != "text" {
                    effects.push(HostEffect::CopyClipboardItem {
                        item,
                        toast_message: Some(toast_msg),
                    });
                } else {
                    let text = item
                        .text
                        .or_else(|| selected_row.as_ref().and_then(|r| r.path.clone()))
                        .unwrap_or(path);
                    effects.push(HostEffect::CopyText {
                        text,
                        toast_message: Some(toast_msg),
                    });
                }
                effects.push(self.state_update_effect());
                return effects;
            }
            let fallback = selected_row
                .and_then(|r| r.path)
                .filter(|p| !p.trim().is_empty())
                .unwrap_or(path);
            if !fallback.trim().is_empty() {
                let toast_msg = self
                    .t("已复制到剪贴板", "Copied clipboard entry")
                    .to_string();
                self.mark_clipboard_consumed_or_stripped();
                effects.push(HostEffect::CopyText {
                    text: fallback,
                    toast_message: Some(toast_msg),
                });
                effects.push(self.state_update_effect());
                return effects;
            }
            effects.push(self.state_update_effect());
            effects.push(toast_error(self.t(
                "该剪贴板条目没有可复制的内容",
                "Clipboard entry has no content to copy",
            )));
            return effects;
        }
        if action_id == "clipboard_save_snippet" {
            let selected_row = self
                .results
                .get(self.selected_index)
                .filter(|r| r.kind == ResultKind::ClipboardItem)
                .cloned();
            let lookup_id = selected_row
                .as_ref()
                .map(|r| r.id.clone())
                .unwrap_or_else(|| path.clone());
            let resolved_text = self
                .clipboard
                .get_item(&lookup_id)
                .and_then(|item| {
                    item.text
                        .clone()
                        .or_else(|| item.file_path.clone())
                        .or_else(|| (!item.paths.is_empty()).then(|| item.paths.join("\n")))
                })
                .or_else(|| {
                    selected_row
                        .and_then(|r| r.path)
                        .filter(|p| !p.trim().is_empty())
                })
                .unwrap_or(path);
            if resolved_text.trim().is_empty() {
                effects.push(self.state_update_effect());
                effects.push(toast_error(self.t(
                    "该剪贴板条目没有可保存为短语的文本",
                    "Clipboard entry has no text to save as a snippet",
                )));
                return effects;
            }
            self.dismiss_transient_state();
            self.pending_snippet_prefill = Some(resolved_text);
            effects.extend([
                HostEffect::HideFloatingPreview,
                HostEffect::HidePanel,
                HostEffect::OpenSettingsWindow(Some("snippets".to_string())),
                self.state_update_effect(),
                self.settings_snapshot_effect(),
                HostEffect::RefreshSettingsProbes,
            ]);
            return effects;
        }
        if matches!(
            action_id.as_str(),
            "clipboard_toggle_pin" | "clipboard_delete" | "clipboard_clear" | "clipboard_ocr"
        ) {
            let selected_clip_id = self
                .results
                .get(self.selected_index)
                .filter(|r| r.kind == ResultKind::ClipboardItem)
                .map(|r| r.id.clone())
                .or_else(|| (!path.trim().is_empty()).then(|| path.clone()));
            let mapped = match action_id.as_str() {
                "clipboard_toggle_pin" => {
                    self.handle_clipboard_action("toggle_pin", selected_clip_id)
                }
                "clipboard_delete" => self.handle_clipboard_action("delete", selected_clip_id),
                "clipboard_ocr" => self.handle_clipboard_action("ocr", selected_clip_id),
                _ => self.handle_clipboard_action("clear_unpinned", None),
            };
            effects.extend(mapped);
            effects.push(HostEffect::ResizePanel);
            return effects;
        }
        if let Some(tab_sub) = action_id.strip_prefix("tab_")
            && matches!(tab_sub, "activate" | "close" | "copy_url" | "copy_markdown")
        {
            let selected_tab = self
                .results
                .get(self.selected_index)
                .filter(|r| r.kind == ResultKind::BrowserTab)
                .cloned();
            let row_id = selected_tab
                .as_ref()
                .map(|r| r.id.clone())
                .unwrap_or_else(|| path.clone());
            let title = selected_tab
                .as_ref()
                .map(|r| r.title.clone())
                .unwrap_or_default();
            let url = selected_tab
                .as_ref()
                .and_then(|r| r.path.clone())
                .or_else(|| (!path.starts_with("tab:") && !path.is_empty()).then(|| path.clone()));
            effects.extend(self.handle_browser_tab_action(
                tab_sub,
                &row_id,
                &title,
                url.as_deref(),
            ));
            return effects;
        }
        if action_id == "run_as_admin"
            && let Some(row) = self.results.get(self.selected_index)
            && row.path.as_deref() == Some(path.as_str())
            && row.availability.as_deref() == Some("placeholder")
        {
            effects.push(self.state_update_effect());
            effects.push(toast_error(self.t(
                "云端占位文件不可直接以管理员运行",
                "Online-only cloud files cannot run as administrator",
            )));
            effects.push(HostEffect::ResizePanel);
            return effects;
        }
        if matches!(
            action_id.as_str(),
            "open" | "reveal" | "launch_app" | "run_as_admin" | "open_url" | "open_location"
        ) || action_id.starts_with("open_in_ai:")
        {
            if let Some(row) = self
                .results
                .get(self.selected_index)
                .filter(|r| r.path.as_deref() == Some(path.as_str()) || r.id == path)
                .cloned()
            {
                self.record_frecency_for_row(&row);
            } else {
                self.record_frecency_key(&path);
            }
        }
        if let Some(tool_id) = action_id.strip_prefix("open_in_ai:")
            && let Some(tool_name) = crate::ai_tools::desktop_tool_copies_path(tool_id)
            && let Some(dir) = crate::ai_tools::target_directory(Path::new(&path))
        {
            let dir_text = dir.to_string_lossy().into_owned();
            let toast = if self.is_zh() {
                format!("已复制目录路径并打开 {tool_name}")
            } else {
                format!("Copied folder path & opened {tool_name}")
            };
            effects.push(HostEffect::CopyText {
                text: dir_text,
                toast_message: Some(toast),
            });
        }
        if action_id == "paste_clipboard"
            && let Some(row) = self.results.get(self.selected_index)
            && row.kind == ResultKind::ClipboardItem
        {
            let outcome = Ok(ActionOutcome::PasteClipboard {
                id: row.id.clone(),
                text: row.path.clone().unwrap_or(path),
            });
            effects.extend(self.apply_action_outcome(outcome));
            return effects;
        }

        let action_effects = self.dispatch_action(&action_id, &path);
        let hiding = action_effects
            .iter()
            .any(|e| matches!(e, HostEffect::HidePanel));
        let has_state_update = action_effects
            .iter()
            .any(|e| matches!(e, HostEffect::SendToUi(HostToUi::StateUpdate { .. })));
        effects.extend(action_effects);
        if !has_state_update {
            effects.push(self.state_update_effect());
        }
        if !hiding {
            effects.push(HostEffect::ResizePanel);
        }
        effects
    }

    pub(super) fn handle_push_folder_scope(
        &mut self,
        path: String,
        name: String,
    ) -> Vec<HostEffect> {
        self.cancel_preview_hydration();
        self.cancel_preview_render();
        if self.scope_stack.last().map(|s| &s.path) != Some(&path) {
            self.scope_stack.push(ScopeBreadcrumb { path, name });
        }
        self.query.clear();
        self.selected_index = 0;
        self.reset_image_search_pagination();
        self.overlay = OverlayState::None;
        self.context_items.clear();
        self.context_menu_dialog = None;
        self.preview_state = PreviewUiState::Hidden;
        let search_gen = self.next_search_gen();
        self.refresh_results_with_options(true, true);
        let mut effects = vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
            state: PreviewUiState::Hidden,
        })];
        if let Some(async_effect) = self.build_schedule_async_search_effect(search_gen) {
            effects.push(async_effect);
        }
        self.pending_force_query_sync.store(true, Ordering::Release);
        effects.push(self.state_update_effect());
        effects.push(HostEffect::ResizePanel);
        effects
    }

    pub(super) fn handle_pop_folder_scope(&mut self) -> Vec<HostEffect> {
        if self.scope_stack.pop().is_none() {
            return Vec::new();
        }
        self.explorer_fayt_origin = None;
        self.fayt_unindexed_folder = None;
        self.fayt_unindexed_cache = None;
        self.fayt_walk_cancel.store(true, Ordering::Release);
        self.cancel_preview_render();
        self.selected_index = 0;
        self.reset_image_search_pagination();
        if self.query.trim().is_empty() && self.scope_stack.is_empty() {
            self.file_sort = lumen_domain::SearchSort::Relevance;
        }
        self.file_sort_menu_open = false;
        let search_gen = self.next_search_gen();
        self.refresh_results_with_options(true, true);
        let mut effects = Vec::new();
        if let Some(async_effect) = self.build_schedule_async_search_effect(search_gen) {
            effects.push(async_effect);
        }
        self.pending_force_query_sync.store(true, Ordering::Release);
        effects.push(self.state_update_effect());
        effects.push(HostEffect::ResizePanel);
        effects
    }

    /// Activates Listary-style Windows File Explorer Find-As-You-Type (`#174`).
    ///
    /// - Valid local folder in indexed scope -> pushes `scope_stack` and searches index (1–5ms).
    /// - Valid local folder NOT in indexed scope -> pushes `scope_stack`, sets `fayt_unindexed_folder`,
    ///   and starts a bounded cancellable background walk (`max_depth=4`, `max_entries=5000`, `200ms`).
    /// - Virtual folder (`This PC` / `Home` / `Recycle Bin`, `folder_path == None`) -> graceful
    ///   fallback waking unscoped search seeded with `initial_text`.
    pub fn activate_explorer_fayt(
        &mut self,
        hwnd: isize,
        tab_hwnd: isize,
        folder_path: Option<PathBuf>,
        initial_text: String,
    ) -> Vec<HostEffect> {
        self.cancel_preview_hydration();
        self.cancel_preview_render();
        self.cancel_ai_prompt();
        self.fayt_walk_cancel.store(true, Ordering::Release);
        self.show_generation = self.show_generation.wrapping_add(1).max(1);
        self.context_stripped_in_show = true;
        self.dialog_dismissed_in_show = true;
        self.recent_files_pending_in_show = false;
        if hwnd != 0 {
            self.last_foreground_hwnd = hwnd;
        }
        self.mode = None;
        self.overlay = OverlayState::None;
        self.context_items.clear();
        self.context_menu_dialog = None;
        self.preview_state = PreviewUiState::Hidden;
        self.ai_card_open = false;
        self.script_card_open = false;
        self.script_arg_prompt_open = false;
        self.quick_tour_open = false;
        self.active_dialog = None;
        self.captured_context = None;
        self.selected_index = 0;
        self.reset_image_search_pagination();
        self.scope_stack.clear();
        self.explorer_fayt_origin = None;
        self.fayt_unindexed_folder = None;
        self.query = initial_text;
        self.pending_force_query_sync.store(true, Ordering::Release);

        let mut effects = Vec::new();
        if let Some(folder) = folder_path {
            let folder_str = folder.to_string_lossy().into_owned();
            let folder_name = folder_display_name(&folder_str);
            self.scope_stack.push(ScopeBreadcrumb {
                path: folder_str.clone(),
                name: folder_name,
            });
            self.explorer_fayt_origin = Some(crate::explorer_fayt::ExplorerFaytOrigin {
                hwnd,
                tab_hwnd,
                folder_path: folder.clone(),
            });

            if !self.engine.is_path_in_indexed_scope(&folder) {
                self.fayt_unindexed_folder = Some(folder_str);
                let cache_valid = self
                    .fayt_unindexed_cache
                    .as_ref()
                    .is_some_and(|c| crate::explorer_fayt::paths_equal_dir(&c.root, &folder));
                if !cache_valid {
                    self.fayt_unindexed_cache = None;
                    self.fayt_walk_gen = self.fayt_walk_gen.wrapping_add(1).max(1);
                    let cancel = Arc::new(AtomicBool::new(false));
                    self.fayt_walk_cancel = Arc::clone(&cancel);
                    effects.push(HostEffect::WalkFaytFolder {
                        generation: self.fayt_walk_gen,
                        folder,
                        cancel,
                    });
                }
            } else {
                self.fayt_unindexed_cache = None;
            }
        } else {
            self.fayt_unindexed_cache = None;
        }

        let search_gen = self.next_search_gen();
        self.refresh_results_with_options(true, true);
        if self.fayt_unindexed_folder.is_none()
            && let Some(async_effect) = self.build_schedule_async_search_effect(search_gen)
        {
            effects.push(async_effect);
        }
        effects.push(self.state_update_effect());
        effects.push(HostEffect::ResizePanel);
        effects
    }

    /// Appends rapid follow-up burst characters captured while Explorer still held foreground.
    pub fn append_explorer_fayt_burst(&mut self, extra: &str) -> Vec<HostEffect> {
        if extra.is_empty() {
            return Vec::new();
        }
        self.query.push_str(extra);
        self.pending_force_query_sync.store(true, Ordering::Release);
        let search_gen = self.next_search_gen();
        self.refresh_results_with_options(true, true);
        self.selected_index = 0;
        let mut effects = Vec::new();
        if self.fayt_unindexed_folder.is_none()
            && let Some(async_effect) = self.build_schedule_async_search_effect(search_gen)
        {
            effects.push(async_effect);
        }
        effects.push(self.state_update_effect());
        effects.push(HostEffect::ResizePanel);
        effects
    }

    /// Applies completed bounded background walk entries for an unindexed FAYT folder.
    pub fn handle_fayt_walk_completed(
        &mut self,
        generation: u64,
        walk: crate::explorer_fayt::FaytWalkResult,
    ) -> Vec<HostEffect> {
        if generation != self.fayt_walk_gen {
            return Vec::new();
        }
        let Some(active_unindexed) = self.fayt_unindexed_folder.as_deref() else {
            return Vec::new();
        };
        if !crate::explorer_fayt::paths_equal_dir(&walk.root, Path::new(active_unindexed)) {
            return Vec::new();
        }
        self.fayt_unindexed_cache = Some(walk);
        self.refresh_results_with_options(false, true);
        vec![self.results_update_effect(), HostEffect::ResizePanel]
    }

    pub(super) fn handle_close_inline_preview(&mut self) -> Vec<HostEffect> {
        self.cancel_preview_hydration();
        self.cancel_preview_render();
        self.overlay = OverlayState::None;
        self.preview_state = PreviewUiState::Hidden;
        vec![
            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state: PreviewUiState::Hidden,
            }),
            self.state_update_effect(),
            HostEffect::ResizePanel,
        ]
    }

    pub(super) fn handle_toggle_inline_preview(&mut self) -> Vec<HostEffect> {
        if matches!(self.overlay, OverlayState::InlinePreview { .. })
            || !matches!(self.preview_state, PreviewUiState::Hidden)
        {
            return self.handle_close_inline_preview();
        }

        let Some(path) = self.selected_preview_path() else {
            return Vec::new();
        };
        self.preview_sheet_index = 0;
        self.preview_pdf_page = 0;
        let mut effects = self.open_inline_preview_for_path(path, true);
        effects.push(self.state_update_effect());
        effects.push(HostEffect::ResizePanel);
        effects
    }

    pub(super) fn handle_open_floating_preview(&mut self) -> Vec<HostEffect> {
        if self.floating_preview_open {
            self.cancel_preview_render();
            self.cancel_preview_hydration();
            self.reset_preview_session();
            return vec![HostEffect::HideFloatingPreview];
        }
        let Some(path) = self.active_or_selected_preview_path() else {
            return Vec::new();
        };
        self.preview_sheet_index = 0;
        self.preview_pdf_page = 0;
        self.open_floating_preview_for_path(path, true)
    }

    pub(super) fn open_floating_preview_for_path(
        &mut self,
        path: String,
        allow_cloud_download: bool,
    ) -> Vec<HostEffect> {
        self.open_floating_preview_with_options(path, allow_cloud_download, false)
    }

    pub(super) fn open_floating_preview_with_options(
        &mut self,
        path: String,
        allow_cloud_download: bool,
        from_explorer: bool,
    ) -> Vec<HostEffect> {
        self.open_floating_preview_with_debounce(path, allow_cloud_download, from_explorer, 0)
    }

    pub(super) fn open_floating_preview_with_debounce(
        &mut self,
        path: String,
        allow_cloud_download: bool,
        from_explorer: bool,
        debounce_ms: u64,
    ) -> Vec<HostEffect> {
        self.floating_preview_from_explorer = from_explorer;
        if let Some(reason) =
            unsupported_quicklook_preview_reason_localized(Path::new(&path), &self.locale)
        {
            self.cancel_preview_render();
            let state = PreviewUiState::Unavailable {
                path,
                reason: reason.clone(),
            };
            self.floating_preview_state = state.clone();
            if from_explorer {
                self.floating_preview_open = true;
                return vec![
                    HostEffect::ShowFloatingPreview(state),
                    self.floating_preview_update_effect(),
                ];
            }
            self.preview_state = state.clone();
            let mut effects = vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state,
            })];
            if self.floating_preview_open {
                effects.push(self.floating_preview_update_effect());
            }
            effects.push(toast_error(reason));
            return effects;
        }
        let generation = self.next_preview_render_gen();
        let loading = PreviewUiState::Loading { path: path.clone() };
        self.floating_preview_state = loading.clone();
        let query = (!from_explorer && !self.query.trim().is_empty())
            .then(|| self.query.trim().to_string());
        let mut effects = if from_explorer {
            self.floating_preview_open = true;
            vec![
                HostEffect::ShowFloatingPreview(loading),
                self.floating_preview_update_effect(),
            ]
        } else {
            self.preview_state = loading.clone();
            let mut list = vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state: loading,
            })];
            if self.floating_preview_open {
                list.push(self.floating_preview_update_effect());
            }
            list
        };
        effects.push(HostEffect::StartPreviewRender {
            generation,
            path,
            query,
            sheet_index: self.preview_sheet_index,
            page: self.preview_pdf_page,
            locale: self.locale.clone(),
            floating: true,
            allow_cloud_download,
            debounce_ms,
        });
        effects
    }

    pub(super) fn handle_cancel_preview_hydration(&mut self) -> Vec<HostEffect> {
        self.cancel_preview_hydration();
        let toast_msg = self
            .t("已取消云端文件下载", "Cancelled cloud download")
            .to_string();
        if self.floating_preview_open
            && let PreviewUiState::Downloading {
                name,
                path,
                provider,
                ..
            } = &self.floating_preview_state
        {
            let state = PreviewUiState::Placeholder {
                name: name.clone(),
                path: path.clone(),
                provider: provider.clone(),
            };
            self.floating_preview_state = state.clone();
            if self.floating_preview_from_explorer {
                return vec![self.floating_preview_update_effect(), toast_info(toast_msg)];
            }
            self.preview_state = state.clone();
            return vec![
                HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                self.floating_preview_update_effect(),
                toast_info(toast_msg),
            ];
        }
        if let PreviewUiState::Downloading {
            name,
            path,
            provider,
            ..
        } = &self.preview_state
        {
            let state = PreviewUiState::Placeholder {
                name: name.clone(),
                path: path.clone(),
                provider: provider.clone(),
            };
            self.preview_state = state.clone();
            return vec![
                HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                toast_info(toast_msg),
            ];
        }
        Vec::new()
    }

    fn localized_keybinding_action_name(
        action: lumen_domain::keybindings::ShortcutActionId,
        is_zh: bool,
    ) -> &'static str {
        use lumen_domain::keybindings::ShortcutActionId as A;
        if is_zh {
            match action {
                A::OpenSettings => "打开偏好设置",
                A::FocusSearch => "聚焦并全选搜索框",
                A::ToggleInlinePreview => "开关右侧内嵌预览",
                A::ToggleFloatingPreview => "开关独立悬浮预览",
                A::ToggleContextMenu => "展开上下文动作菜单",
                A::AlternateAction => "备选动作 / 翻译原位替换",
                A::RunAsAdmin => "以管理员身份运行",
                A::CopyName => "复制文件名",
                A::CopyPath => "复制完整路径",
                A::ClipboardQuickAction => "剪贴板 / 短语仅复制",
                A::AskAiSelected => "已选文件送入 AI 助手",
                A::StripContext => "清除划词 / 剪贴板横幅",
                A::QuickAction1 => "上下文快捷动作 1",
                A::QuickAction2 => "上下文快捷动作 2",
                A::QuickAction3 => "上下文快捷动作 3",
                A::QuickAction4 => "上下文快捷动作 4",
            }
        } else {
            match action {
                A::OpenSettings => "Open Settings",
                A::FocusSearch => "Focus & Select Search",
                A::ToggleInlinePreview => "Toggle Inline Preview",
                A::ToggleFloatingPreview => "Toggle Floating Preview",
                A::ToggleContextMenu => "Toggle Action Menu",
                A::AlternateAction => "Alternate Action / Replace Selection",
                A::RunAsAdmin => "Run as Administrator",
                A::CopyName => "Copy File Name",
                A::CopyPath => "Copy Full Path",
                A::ClipboardQuickAction => "Copy Clipboard / Snippet Only",
                A::AskAiSelected => "Ask AI with Selected Files",
                A::StripContext => "Strip Captured Context",
                A::QuickAction1 => "Context Quick Action 1",
                A::QuickAction2 => "Context Quick Action 2",
                A::QuickAction3 => "Context Quick Action 3",
                A::QuickAction4 => "Context Quick Action 4",
            }
        }
    }

    fn localized_keybinding_error(
        err: &lumen_domain::keybindings::KeybindingError,
        is_zh: bool,
    ) -> String {
        use lumen_domain::keybindings::{KeybindingError as E, ShortcutActionId};
        match err {
            E::MissingModifier => if is_zh {
                "请搭配 Ctrl / Alt 修饰键，或使用 F1–F12 功能键。"
            } else {
                "Combine with Ctrl or Alt, or use an F1–F12 function key."
            }
            .to_string(),
            E::ShiftOnlyPrintableDisallowed => if is_zh {
                "不可仅用 Shift 搭配字符键（会影响搜索框输入大写字母与符号）。"
            } else {
                "Shift alone with a character key cannot be bound (breaks typing uppercase & symbols)."
            }
            .to_string(),
            E::WinModifierDisallowedInPanel => if is_zh {
                "面板内快捷键不支持 Win 修饰键（Windows 系统会全局截获 Win 组合键）。"
            } else {
                "Win modifier is reserved by Windows shell and cannot be used for in-panel shortcuts."
            }
            .to_string(),
            E::ReservedTextEditing { label } => {
                if is_zh {
                    format!("{label} 用于搜索框文本编辑，不可重绑。")
                } else {
                    format!("{label} is reserved for search input text editing.")
                }
            }
            E::ReservedSystem { label } => {
                if is_zh {
                    format!("{label} 为系统保留快捷键，不可重绑。")
                } else {
                    format!("{label} is reserved by Windows.")
                }
            }
            E::ConflictsWithGlobalHotKey { global_label } => {
                if is_zh {
                    format!("与全局呼出快捷键（{global_label}）冲突，请先修改全局快捷键或选择其他组合。")
                } else {
                    format!("Conflicts with global hotkey ({global_label}). Choose another combination.")
                }
            }
            E::ConflictsWithAction {
                existing_action_id,
                existing_label,
            } => {
                let name = ShortcutActionId::parse_id(existing_action_id)
                    .map(|a| Self::localized_keybinding_action_name(a, is_zh))
                    .unwrap_or(existing_action_id.as_str());
                if is_zh {
                    format!("{existing_label} 已被「{name}」占用。")
                } else {
                    format!("{existing_label} is already assigned to “{name}”.")
                }
            }
            _ => if is_zh {
                "不支持此按键组合，请使用修饰键搭配字母、数字、常用符号、空格、回车、退格或 F1–F12。"
            } else {
                "Unsupported shortcut. Use modifiers with letters, digits, punctuation, Space, Enter, Backspace, or F1–F12."
            }
            .to_string(),
        }
    }

    fn finish_hotkey_recording_effects(&mut self) -> Vec<HostEffect> {
        let mut effects = Vec::new();
        if self.hotkey_recording {
            self.hotkey_recording = false;
            effects.push(HostEffect::SetHotKeyRecording(false));
        }
        if self.panel_keybinding_recording {
            self.panel_keybinding_recording = false;
            effects.push(HostEffect::SetPanelKeybindingRecording(false));
        }
        effects
    }

    pub(super) fn localized_tiling_hotkey_label<'a>(
        action: lumen_domain::window_layout::TilingHotkeyAction,
        locale: &str,
    ) -> &'a str {
        use lumen_domain::window_layout::TilingHotkeyAction as A;
        let key = match action {
            A::LeftHalf => "settings.tiling_hotkey.left_half",
            A::RightHalf => "settings.tiling_hotkey.right_half",
            A::Maximize => "settings.tiling_hotkey.maximize",
            A::Center => "settings.tiling_hotkey.center",
            A::Swap => "settings.tiling_hotkey.swap",
            A::Rotate => "settings.tiling_hotkey.rotate",
        };
        crate::i18n::t(locale, key)
    }

    fn handle_set_tiling_hotkey(
        &mut self,
        raw_action: &str,
        shortcut: Option<&str>,
    ) -> Vec<HostEffect> {
        let Some(action) = parse_tiling_hotkey_action(raw_action) else {
            let msg = if self.is_zh() {
                format!("未知的窗口平铺快捷键动作：{raw_action}")
            } else {
                format!("Unknown window tiling hotkey action: {raw_action}")
            };
            let mut effects = self.finish_hotkey_recording_effects();
            effects.push(toast_error(msg));
            effects.push(self.settings_snapshot_effect());
            return effects;
        };

        let trimmed = shortcut.map(str::trim).filter(|s| !s.is_empty());
        let Some(spec) = trimmed else {
            self.hotkey_recording = false;
            self.panel_keybinding_recording = false;
            self.settings_mut().tiling_hotkeys.set(action, None);
            self.set_tiling_hotkey_status(action, None);
            let mut effects = self.persist_settings();
            effects.push(self.settings_snapshot_effect());
            effects.push(HostEffect::RebindTilingHotKey {
                action,
                config: None,
            });
            return effects;
        };

        let Some(candidate) = HotKeyConfig::parse(spec) else {
            let msg = if self.is_zh() {
                "窗口平铺快捷键无效，请使用组合键或功能键"
            } else {
                "Invalid tiling shortcut: use a modifier combo or F-key"
            };
            let mut effects = self.finish_hotkey_recording_effects();
            effects.push(toast_error(msg));
            effects.push(self.settings_snapshot_effect());
            return effects;
        };

        if candidate.is_standalone_win_key() || candidate.is_double_tap() {
            let msg = if self.is_zh() {
                "单按 Win / RWin 键及双击修饰键仅支持主启动器，请为窗口平铺使用组合键或功能键"
            } else {
                "Standalone Win / RWin tap and double-tap modifiers are reserved for the main launcher hotkey. Use a modifier combo or F-key."
            };
            let mut effects = self.finish_hotkey_recording_effects();
            effects.push(toast_error(msg));
            effects.push(self.settings_snapshot_effect());
            return effects;
        }

        if candidate == self.settings.hotkey {
            let msg = if self.is_zh() {
                "此快捷键已用于主启动器全局呼出，请更换其他组合键"
            } else {
                "This shortcut is already assigned to the main launcher hotkey."
            };
            let mut effects = self.finish_hotkey_recording_effects();
            effects.push(toast_error(msg));
            effects.push(self.settings_snapshot_effect());
            return effects;
        }

        if self.settings.clipboard_hotkey == Some(candidate) {
            let msg = if self.is_zh() {
                "此快捷键已用于全局剪贴板历史，请更换其他组合键"
            } else {
                "This shortcut is already assigned to Global Clipboard History."
            };
            let mut effects = self.finish_hotkey_recording_effects();
            effects.push(toast_error(msg));
            effects.push(self.settings_snapshot_effect());
            return effects;
        }

        if let Some(other_action) = self.settings.tiling_hotkeys.find_action_for(candidate)
            && other_action != action
        {
            let other_label = Self::localized_tiling_hotkey_label(other_action, self.locale());
            let msg = if self.is_zh() {
                format!("此快捷键已用于「{other_label}」，请更换其他组合键")
            } else {
                format!("This shortcut is already assigned to “{other_label}”.")
            };
            let mut effects = self.finish_hotkey_recording_effects();
            effects.push(toast_error(msg));
            effects.push(self.settings_snapshot_effect());
            return effects;
        }

        if let Some(chord) = lumen_domain::keybindings::parse_global_hotkey_for_conflict(Some(
            &candidate.format_shortcut(),
        )) && let Some(conflict_action) =
            lumen_domain::keybindings::find_panel_conflict_for_global(
                lumen_domain::keybindings::Platform::Windows,
                &self.settings.keybindings,
                chord,
            )
        {
            let action_name = Self::localized_keybinding_action_name(conflict_action, self.is_zh());
            let msg = if self.is_zh() {
                format!("此快捷键已用于面板内「{action_name}」，请更换组合键或先修改该面板快捷键")
            } else {
                format!("This shortcut is already assigned to in-panel action “{action_name}”.")
            };
            let mut effects = self.finish_hotkey_recording_effects();
            effects.push(toast_error(msg));
            effects.push(self.settings_snapshot_effect());
            return effects;
        }

        self.hotkey_recording = false;
        self.panel_keybinding_recording = false;
        self.pending_keybinding_conflict = None;
        self.settings_mut()
            .tiling_hotkeys
            .set(action, Some(candidate));
        self.set_tiling_hotkey_status(
            action,
            Some(HotKeyStatus {
                active: false,
                shortcut: candidate.format_shortcut(),
                conflict: None,
            }),
        );
        let mut effects = self.persist_settings();
        effects.push(self.settings_snapshot_effect());
        effects.push(HostEffect::RebindTilingHotKey {
            action,
            config: Some(candidate),
        });
        effects
    }

    fn handle_set_keybinding(
        &mut self,
        action_id: &str,
        chord: Option<&str>,
        conflict_mode: Option<&str>,
    ) -> Vec<HostEffect> {
        use lumen_domain::keybindings::{
            ConflictMode, KeybindingError, Platform, apply_keybinding_change,
            parse_global_hotkey_for_conflict,
        };
        let mode = match conflict_mode.map(str::trim) {
            Some("swap") => ConflictMode::Swap,
            Some("replace") => ConflictMode::Replace,
            _ => ConflictMode::Reject,
        };
        let global_chord =
            parse_global_hotkey_for_conflict(Some(&self.settings.hotkey.format_shortcut()));
        if let Some(clip_hk) = self.settings.clipboard_hotkey
            && let Some(clip_chord) =
                parse_global_hotkey_for_conflict(Some(&clip_hk.format_shortcut()))
            && parse_global_hotkey_for_conflict(chord) == Some(clip_chord)
        {
            self.pending_keybinding_conflict = None;
            let msg = if self.is_zh() {
                "此快捷键与全局剪贴板快捷键冲突，请更换其他组合键"
            } else {
                "This shortcut conflicts with the global Clipboard History hotkey."
            };
            return vec![toast_error(msg), self.settings_snapshot_effect()];
        }
        let parsed_candidate_chord = parse_global_hotkey_for_conflict(chord);
        if let Some(cand_chord) = parsed_candidate_chord {
            for (tiling_act, tiling_hk) in self.settings.tiling_hotkeys.configured_entries() {
                if parse_global_hotkey_for_conflict(Some(&tiling_hk.format_shortcut()))
                    == Some(cand_chord)
                {
                    self.pending_keybinding_conflict = None;
                    let act_label = Self::localized_tiling_hotkey_label(tiling_act, self.locale());
                    let msg = if self.is_zh() {
                        format!("此快捷键与全局窗口平铺「{act_label}」冲突，请更换其他组合键")
                    } else {
                        format!("This shortcut conflicts with global tiling hotkey “{act_label}”.")
                    };
                    return vec![toast_error(msg), self.settings_snapshot_effect()];
                }
            }
        }
        let current_resolved = self.settings.resolved_keybindings();
        let target_has_binding = current_resolved
            .iter()
            .find(|r| r.action_id == action_id)
            .is_some_and(|r| r.current_canonical.is_some());

        match apply_keybinding_change(
            Platform::Windows,
            &self.settings.keybindings,
            action_id,
            chord,
            global_chord,
            mode,
        ) {
            Ok(applied) => {
                self.pending_keybinding_conflict = None;
                self.settings_mut().keybindings = applied.overrides;
                let mut effects = self.persist_settings();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects
            }
            Err(KeybindingError::ConflictsWithAction {
                existing_action_id,
                existing_label,
            }) => {
                self.pending_keybinding_conflict = Some(crate::protocol::KeybindingConflictView {
                    target_action_id: action_id.to_string(),
                    candidate_canonical: chord.unwrap_or("").to_string(),
                    candidate_label: existing_label,
                    existing_action_id,
                    can_swap: target_has_binding,
                });
                vec![self.settings_snapshot_effect()]
            }
            Err(other) => {
                self.pending_keybinding_conflict = None;
                let msg = Self::localized_keybinding_error(&other, self.is_zh());
                vec![toast_error(msg), self.settings_snapshot_effect()]
            }
        }
    }

    fn handle_reset_keybinding(&mut self, action_id: &str) -> Vec<HostEffect> {
        use lumen_domain::keybindings::{
            ConflictMode, Platform, parse_global_hotkey_for_conflict, reset_single_keybinding,
        };
        let global_chord =
            parse_global_hotkey_for_conflict(Some(&self.settings.hotkey.format_shortcut()));
        if let Some(clip_hk) = self.settings.clipboard_hotkey
            && let Some(clip_chord) =
                parse_global_hotkey_for_conflict(Some(&clip_hk.format_shortcut()))
        {
            let target_default = self
                .settings
                .resolved_keybindings()
                .into_iter()
                .find(|r| r.action_id == action_id)
                .and_then(|r| r.default_canonical);
            if parse_global_hotkey_for_conflict(target_default.as_deref()) == Some(clip_chord) {
                let msg = if self.is_zh() {
                    "默认快捷键与全局剪贴板快捷键冲突，请先修改剪贴板快捷键"
                } else {
                    "The default shortcut conflicts with the global Clipboard History hotkey. Change the clipboard hotkey first."
                };
                return vec![toast_error(msg), self.settings_snapshot_effect()];
            }
        }
        match reset_single_keybinding(
            Platform::Windows,
            &self.settings.keybindings,
            action_id,
            global_chord,
            ConflictMode::Swap,
        ) {
            Ok(applied) => {
                self.pending_keybinding_conflict = None;
                self.settings_mut().keybindings = applied.overrides;
                let mut effects = self.persist_settings();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects
            }
            Err(err) => {
                let msg = Self::localized_keybinding_error(&err, self.is_zh());
                vec![toast_error(msg), self.settings_snapshot_effect()]
            }
        }
    }

    fn apply_dynamic_context_action_shortcuts(&self, items: &mut [ContextActionItem]) {
        use lumen_domain::keybindings::ShortcutActionId as A;
        let resolved = self.settings.resolved_keybindings();
        let label = |id: A| -> Option<String> {
            resolved
                .iter()
                .find(|r| r.action_id == id.as_str())
                .and_then(|r| r.current_label.clone())
        };
        let alt_label = label(A::AlternateAction);
        let admin_label = label(A::RunAsAdmin);
        let copy_name_label = label(A::CopyName);
        let copy_path_label = label(A::CopyPath);
        let inline_preview_label = label(A::ToggleInlinePreview);
        let clip_copy_label = label(A::ClipboardQuickAction);

        for item in items.iter_mut() {
            match item.id.as_str() {
                "open"
                    if item.shortcut.is_some()
                        && self.settings.default_file_action
                            != crate::protocol::DefaultFileAction::Open =>
                {
                    item.shortcut = alt_label.clone();
                }
                "reveal"
                    if item.shortcut.is_some()
                        && self.settings.default_file_action
                            != crate::protocol::DefaultFileAction::Reveal =>
                {
                    item.shortcut = alt_label.clone();
                }
                "open_location" => {
                    item.shortcut = alt_label.clone();
                }
                "run_as_admin" => {
                    item.shortcut = admin_label.clone();
                }
                "copy_name" => {
                    item.shortcut = copy_name_label.clone();
                }
                "copy_path" => {
                    item.shortcut = copy_path_label.clone();
                }
                "preview" => {
                    item.shortcut = match &inline_preview_label {
                        Some(k) => Some(format!("Space / {k}")),
                        None => Some("Space".to_string()),
                    };
                }
                "copy_clipboard" | "copy_snippet" => {
                    item.shortcut = clip_copy_label.clone();
                }
                _ => {}
            }
        }
    }
}

impl AgentFileSearch {
    pub fn run(self, engine: &EngineHandle) -> HostToUi {
        let home = lumen::agent::policy::user_home_dir();
        let hits = engine
            .search(&self.query, lumen::Mode::Name, self.limit)
            .unwrap_or_default()
            .into_iter()
            .filter(|hit| {
                hit.availability != "placeholder"
                    && !lumen::agent::policy::is_blocked_agent_path(Path::new(&hit.path))
            })
            .take(self.limit)
            .map(|hit| {
                let path = Path::new(&hit.path);
                let name = if hit.name.is_empty() {
                    path.file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                } else {
                    hit.name
                };
                let parent = abbreviate_home_prefix(
                    path.parent().and_then(Path::to_str).unwrap_or_default(),
                    home.as_deref().and_then(Path::to_str),
                );
                crate::protocol::AgentIndexedFileHit {
                    path: hit.path,
                    name,
                    parent,
                    kind: hit.kind,
                }
            })
            .collect();
        HostToUi::AgentSearchFilesResult {
            request_id: self.request_id,
            query: self.query,
            hits,
        }
    }
}

fn parse_sort_action_arg(raw: &str) -> Option<lumen_domain::SearchSort> {
    match raw {
        "relevance" => Some(lumen_domain::SearchSort::Relevance),
        "time_desc" => Some(lumen_domain::SearchSort::TimeDesc),
        "time_asc" => Some(lumen_domain::SearchSort::TimeAsc),
        "size_desc" => Some(lumen_domain::SearchSort::SizeDesc),
        "size_asc" => Some(lumen_domain::SearchSort::SizeAsc),
        _ => None,
    }
}

fn abbreviate_home_prefix(parent: &str, home_prefix: Option<&str>) -> String {
    if let Some(home) = home_prefix {
        let home = home.trim_end_matches(['\\', '/']).replace('\\', "/");
        let normalized = parent.replace('\\', "/");
        if !home.is_empty()
            && let Some((prefix, rest)) = normalized.split_at_checked(home.len())
            && prefix.eq_ignore_ascii_case(&home)
            && (rest.is_empty() || rest.starts_with('/'))
        {
            return format!("~{rest}");
        }
    }
    parent.to_string()
}

#[test]
fn agent_display_paths_preserve_multibyte_names_across_home_boundaries() {
    let other = r"C:\Users\中文\Docs";
    assert_eq!(abbreviate_home_prefix(other, Some(r"C:\Users\a")), other);
    assert_eq!(
        abbreviate_home_prefix(other, Some(r"c:\users\中文")),
        "~/Docs"
    );
}
