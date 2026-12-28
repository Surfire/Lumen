//! Search, preview, script, Gemma, updater, and settings mutation handlers for [`HostCore`].

use super::*;

impl HostCore {
    pub fn handle_preview_hydration_event(&mut self, msg: PreviewHydrationMsg) -> Vec<HostEffect> {
        if msg.generation != self.preview_hydration_gen {
            return Vec::new();
        }
        match msg.event {
            HydrationEvent::Progress(progress) => {
                let state = PreviewUiState::Downloading {
                    name: msg.name,
                    path: msg.path,
                    provider: msg.provider,
                    progress,
                };
                if msg.floating {
                    self.floating_preview_state = state.clone();
                    if self.floating_preview_from_explorer {
                        return vec![self.floating_preview_update_effect()];
                    }
                    self.preview_state = state.clone();
                    return vec![
                        HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                        self.floating_preview_update_effect(),
                    ];
                }
                self.preview_state = state.clone();
                vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                    state,
                })]
            }
            HydrationEvent::Completed => {
                let cmp = normalize_cmp_path(&msg.path);
                for row in &mut self.results {
                    if row
                        .path
                        .as_deref()
                        .is_some_and(|p| normalize_cmp_path(p) == cmp)
                    {
                        row.availability = Some("local".to_string());
                        if row.snippet.as_deref().is_some_and(|s| !s.is_empty()) {
                            row.has_preview = true;
                        }
                    }
                }
                if msg.floating {
                    if self.floating_preview_from_explorer {
                        self.open_floating_preview_with_options(msg.path, false, true)
                    } else {
                        let mut effects = self.open_floating_preview_for_path(msg.path, false);
                        effects.push(self.state_update_effect());
                        effects
                    }
                } else {
                    let mut effects = self.open_inline_preview_for_path(msg.path, false);
                    effects.push(self.state_update_effect());
                    effects.push(HostEffect::ResizePanel);
                    effects
                }
            }
            HydrationEvent::Cancelled => {
                let state = PreviewUiState::Placeholder {
                    name: msg.name,
                    path: msg.path,
                    provider: msg.provider,
                };
                if msg.floating {
                    self.floating_preview_state = state.clone();
                    if self.floating_preview_from_explorer {
                        return vec![self.floating_preview_update_effect()];
                    }
                    self.preview_state = state.clone();
                    return vec![
                        HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                        self.floating_preview_update_effect(),
                    ];
                }
                self.preview_state = state.clone();
                vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                    state,
                })]
            }
            HydrationEvent::Failed(reason) => {
                let state = PreviewUiState::Unavailable {
                    path: msg.path,
                    reason: reason.clone(),
                };
                if msg.floating {
                    self.floating_preview_state = state.clone();
                    if self.floating_preview_from_explorer {
                        return vec![
                            HostEffect::ShowFloatingPreview(state),
                            self.floating_preview_update_effect(),
                        ];
                    }
                    self.preview_state = state.clone();
                    return vec![
                        HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                        self.floating_preview_update_effect(),
                        toast_error(reason),
                    ];
                }
                self.preview_state = state.clone();
                vec![
                    HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                    toast_error(reason),
                ]
            }
        }
    }

    pub(super) fn handle_preview_sheet_select(&mut self, index: usize) -> Vec<HostEffect> {
        self.preview_sheet_index = index;
        let Some(path) = self.active_or_selected_preview_path() else {
            return Vec::new();
        };
        let floating = self.floating_preview_open
            && !matches!(self.overlay, OverlayState::InlinePreview { .. });
        if let Some(reason) =
            unsupported_quicklook_preview_reason_localized(Path::new(&path), &self.locale)
        {
            let state = PreviewUiState::Unavailable {
                path,
                reason: reason.clone(),
            };
            if floating {
                self.floating_preview_state = state.clone();
                if self.floating_preview_from_explorer {
                    return vec![
                        HostEffect::ShowFloatingPreview(state),
                        self.floating_preview_update_effect(),
                    ];
                }
                self.preview_state = state.clone();
                return vec![
                    HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                    self.floating_preview_update_effect(),
                    toast_error(reason),
                ];
            }
            self.preview_state = state.clone();
            return vec![
                HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                toast_error(reason),
            ];
        }
        let generation = self.next_preview_render_gen();
        let loading = PreviewUiState::Loading { path: path.clone() };
        let query = (!self.floating_preview_from_explorer && !self.query.trim().is_empty())
            .then(|| self.query.trim().to_string());
        let mut effects = if floating {
            self.floating_preview_state = loading.clone();
            if self.floating_preview_from_explorer {
                vec![self.floating_preview_update_effect()]
            } else {
                self.preview_state = loading.clone();
                vec![
                    HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state: loading }),
                    self.floating_preview_update_effect(),
                ]
            }
        } else {
            self.preview_state = loading.clone();
            vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state: loading,
            })]
        };
        effects.push(HostEffect::StartPreviewRender {
            generation,
            path,
            query,
            sheet_index: index,
            page: self.preview_pdf_page,
            locale: self.locale.clone(),
            floating,
            allow_cloud_download: false,
            debounce_ms: 0,
        });
        effects
    }

    pub(super) fn handle_preview_pdf_page(&mut self, page: usize) -> Vec<HostEffect> {
        let clamped_page = page.max(1);
        self.preview_pdf_page = clamped_page;
        let Some(path) = self.active_or_selected_preview_path() else {
            return Vec::new();
        };
        let floating = self.floating_preview_open
            && !matches!(self.overlay, OverlayState::InlinePreview { .. });
        if let Some(reason) =
            unsupported_quicklook_preview_reason_localized(Path::new(&path), &self.locale)
        {
            let state = PreviewUiState::Unavailable {
                path,
                reason: reason.clone(),
            };
            if floating {
                self.floating_preview_state = state.clone();
                if self.floating_preview_from_explorer {
                    return vec![
                        HostEffect::ShowFloatingPreview(state),
                        self.floating_preview_update_effect(),
                    ];
                }
                self.preview_state = state.clone();
                return vec![
                    HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                    self.floating_preview_update_effect(),
                    toast_error(reason),
                ];
            }
            self.preview_state = state.clone();
            return vec![
                HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                toast_error(reason),
            ];
        }
        let generation = self.next_preview_render_gen();
        let loading = PreviewUiState::Loading { path: path.clone() };
        let query = (!self.floating_preview_from_explorer && !self.query.trim().is_empty())
            .then(|| self.query.trim().to_string());
        let mut effects = if floating {
            self.floating_preview_state = loading.clone();
            if self.floating_preview_from_explorer {
                vec![self.floating_preview_update_effect()]
            } else {
                self.preview_state = loading.clone();
                vec![
                    HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state: loading }),
                    self.floating_preview_update_effect(),
                ]
            }
        } else {
            self.preview_state = loading.clone();
            vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state: loading,
            })]
        };
        effects.push(HostEffect::StartPreviewRender {
            generation,
            path,
            query,
            sheet_index: self.preview_sheet_index,
            page: clamped_page,
            locale: self.locale.clone(),
            floating,
            allow_cloud_download: false,
            debounce_ms: 0,
        });
        effects
    }

    /// Processes an asynchronous [`PreviewOutcome`] returned by the preview worker thread,
    /// dropping stale results whose `generation` no longer matches `self.preview_render_gen`.
    pub fn handle_preview_render_completed(
        &mut self,
        msg: PreviewRenderResultMsg,
    ) -> Vec<HostEffect> {
        if msg.generation != self.preview_render_gen.load(Ordering::Acquire) {
            return Vec::new();
        }
        match msg.outcome {
            PreviewOutcome::Ready(payload) => {
                self.preview_pdf_page = payload.current_page;
                let state = PreviewUiState::Ready(payload);
                if msg.floating {
                    self.floating_preview_open = true;
                    self.floating_preview_state = state.clone();
                    let floating_msg = self.floating_preview_update_effect();
                    let show = HostEffect::ShowFloatingPreview(state.clone());
                    if self.floating_preview_from_explorer {
                        vec![show, floating_msg]
                    } else if matches!(self.overlay, OverlayState::InlinePreview { .. }) {
                        self.preview_state = state.clone();
                        vec![
                            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                            show,
                            floating_msg,
                        ]
                    } else {
                        self.preview_state = PreviewUiState::Hidden;
                        vec![
                            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                                state: PreviewUiState::Hidden,
                            }),
                            show,
                            floating_msg,
                        ]
                    }
                } else {
                    self.overlay = OverlayState::InlinePreview { path: msg.path };
                    self.preview_state = state.clone();
                    vec![
                        HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                        self.state_update_effect(),
                        HostEffect::ResizePanel,
                    ]
                }
            }
            PreviewOutcome::Placeholder {
                name,
                path,
                provider,
            } => {
                if msg.allow_cloud_download {
                    let mut effects =
                        self.begin_preview_hydration(name, path, provider, msg.floating);
                    if !(msg.floating && self.floating_preview_from_explorer) {
                        effects.push(self.state_update_effect());
                        effects.push(HostEffect::ResizePanel);
                    }
                    effects
                } else {
                    let state = PreviewUiState::Placeholder {
                        name: name.clone(),
                        path: path.clone(),
                        provider: provider.clone(),
                    };
                    if !msg.floating {
                        self.preview_state = state.clone();
                        self.overlay = OverlayState::InlinePreview { path };
                        vec![
                            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                            self.state_update_effect(),
                            HostEffect::ResizePanel,
                        ]
                    } else {
                        self.floating_preview_state = state.clone();
                        if self.floating_preview_from_explorer {
                            self.floating_preview_open = true;
                            return vec![
                                HostEffect::ShowFloatingPreview(state),
                                self.floating_preview_update_effect(),
                            ];
                        }
                        self.preview_state = state.clone();
                        let msg_text = if self.is_zh() {
                            format!("{name}（{provider}）仅云端保存")
                        } else {
                            format!("{name} ({provider}) is cloud-only")
                        };
                        let mut effects =
                            vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                                state,
                            })];
                        if self.floating_preview_open {
                            effects.push(self.floating_preview_update_effect());
                        }
                        effects.push(toast_info(msg_text));
                        effects
                    }
                }
            }
            PreviewOutcome::Unavailable { path, reason } => {
                let state = PreviewUiState::Unavailable {
                    path: path.clone(),
                    reason: reason.clone(),
                };
                if msg.floating {
                    self.floating_preview_state = state.clone();
                    if self.floating_preview_from_explorer {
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
                    effects
                } else {
                    self.preview_state = state.clone();
                    self.overlay = OverlayState::InlinePreview { path };
                    vec![
                        HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                        self.state_update_effect(),
                        HostEffect::ResizePanel,
                    ]
                }
            }
        }
    }

    pub(super) fn dispatch_action(&mut self, action_id: &str, path: &str) -> Vec<HostEffect> {
        self.apply_action_outcome(execute_action_localized(action_id, path, self.is_zh()))
    }

    pub fn fill_query_from_host(&mut self, query: String) -> Vec<HostEffect> {
        self.scope_stack.clear();
        self.mode = None;
        self.apply_action_outcome(Ok(ActionOutcome::FillQuery(query)))
    }

    pub(super) fn apply_action_outcome(
        &mut self,
        outcome: Result<ActionOutcome>,
    ) -> Vec<HostEffect> {
        match outcome {
            Ok(ActionOutcome::NoOp) => Vec::new(),
            Ok(ActionOutcome::DismissPanel) => {
                self.dismiss_transient_state();
                vec![
                    HostEffect::HideFloatingPreview,
                    HostEffect::HidePanel,
                    self.state_update_effect(),
                ]
            }
            Ok(ActionOutcome::FillQuery(prefix)) => {
                self.query = prefix;
                self.selected_index = 0;
                self.reset_image_search_pagination();
                self.overlay = OverlayState::None;
                self.context_items.clear();
                self.context_menu_dialog = None;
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
            Ok(ActionOutcome::CopyText { text, toast }) => {
                self.mark_clipboard_consumed_or_stripped();
                vec![HostEffect::CopyText {
                    text,
                    toast_message: Some(toast),
                }]
            }
            Ok(ActionOutcome::DeferredShellAction { action_id, path }) => {
                self.dismiss_transient_state();
                vec![
                    HostEffect::HideFloatingPreview,
                    HostEffect::HidePanel,
                    self.state_update_effect(),
                    HostEffect::PerformShellAction { action_id, path },
                ]
            }
            Ok(ActionOutcome::Toast { message, is_error }) => {
                if !is_error && (message.starts_with("Copied:") || message.starts_with("已复制"))
                {
                    self.mark_clipboard_consumed_or_stripped();
                }
                vec![HostEffect::SendToUi(HostToUi::Toast { message, is_error })]
            }
            Ok(ActionOutcome::PushFolderScope { path, name }) => {
                self.handle_push_folder_scope(path, name)
            }
            Ok(ActionOutcome::OpenInlinePreview { path }) => {
                let mut effects = self.open_inline_preview_for_path(path, true);
                effects.push(self.state_update_effect());
                effects.push(HostEffect::ResizePanel);
                effects
            }
            Ok(ActionOutcome::OpenSettings(tab)) => {
                self.dismiss_transient_state();
                vec![
                    HostEffect::HideFloatingPreview,
                    HostEffect::HidePanel,
                    HostEffect::OpenSettingsWindow(tab),
                ]
            }
            Ok(ActionOutcome::ActivateSnippet(id)) => self.activate_snippet_by_id(&id),
            Ok(ActionOutcome::PasteClipboard { id, text }) => {
                if let Some(item) = self.clipboard.get_item(&id).cloned() {
                    self.mark_clipboard_consumed_or_stripped();
                    let target_hwnd = self.last_foreground_hwnd;
                    self.dismiss_transient_state();
                    return vec![
                        HostEffect::PasteClipboardItem {
                            clip_ids: vec![item.id.clone()],
                            item,
                            target_hwnd,
                        },
                        HostEffect::HideFloatingPreview,
                        HostEffect::HidePanel,
                    ];
                }
                let resolved = if !text.trim().is_empty() {
                    text
                } else {
                    self.clipboard.get_text(&id).unwrap_or_default().to_string()
                };
                if resolved.is_empty() {
                    return vec![toast_error(self.t(
                        "该剪贴板条目没有可粘贴的内容",
                        "Clipboard entry has no text to paste",
                    ))];
                }
                self.mark_clipboard_consumed_or_stripped();
                let target_hwnd = self.last_foreground_hwnd;
                self.dismiss_transient_state();
                vec![
                    HostEffect::PasteText {
                        clip_ids: vec![id],
                        text: resolved,
                        target_hwnd,
                    },
                    HostEffect::HideFloatingPreview,
                    HostEffect::HidePanel,
                ]
            }
            Ok(ActionOutcome::RunWindowCommand(cmd_id)) => {
                let target_hwnd = self.last_foreground_hwnd;
                self.dismiss_transient_state();
                vec![
                    HostEffect::HideFloatingPreview,
                    HostEffect::HidePanel,
                    HostEffect::ExecuteWindowCommand {
                        cmd_id,
                        target_hwnd,
                    },
                ]
            }
            Ok(ActionOutcome::RunScript(id)) => self.handle_run_script(&id),
            Ok(ActionOutcome::RunAi {
                mode,
                text,
                target_lang,
            }) => self.handle_run_ai_prompt(mode, text, target_lang),
            Ok(ActionOutcome::OpenUrl(url)) => {
                self.dismiss_transient_state();
                vec![
                    HostEffect::HideFloatingPreview,
                    HostEffect::HidePanel,
                    HostEffect::OpenUrl(url),
                ]
            }
            Ok(ActionOutcome::EmptyRecycleBin) => {
                self.dismiss_transient_state();
                vec![
                    HostEffect::HideFloatingPreview,
                    HostEffect::HidePanel,
                    HostEffect::EmptyRecycleBin,
                ]
            }
            Ok(ActionOutcome::RunClipboardOcr { id }) => {
                self.handle_clipboard_action("ocr", Some(id))
            }
            Ok(ActionOutcome::RunBrowserTabAction {
                action,
                row_id,
                title,
                url,
            }) => self.handle_browser_tab_action(&action, &row_id, &title, url.as_deref()),
            Err(err) => vec![toast_error(err.to_string())],
        }
    }

    pub(super) fn execute_quick_switch_target(
        &mut self,
        dialog: DialogContext,
        path: &str,
        is_dir: bool,
    ) -> Vec<HostEffect> {
        self.dismiss_transient_state();
        vec![
            HostEffect::HideFloatingPreview,
            HostEffect::ExecuteQuickSwitch {
                dialog,
                path: PathBuf::from(path),
                is_dir,
            },
            HostEffect::HidePanel,
        ]
    }

    pub(super) fn handle_open_citation_preview(
        &mut self,
        path: String,
        query: String,
        pdf_page: Option<u32>,
    ) -> Vec<HostEffect> {
        if Path::new(&path).is_dir() {
            return vec![HostEffect::PerformShellAction {
                action_id: "open".to_string(),
                path,
            }];
        }
        self.preview_sheet_index = 0;
        self.preview_pdf_page = pdf_page.map(|p| p.max(1) as usize).unwrap_or(0);
        if let Some(reason) =
            unsupported_quicklook_preview_reason_localized(Path::new(&path), &self.locale)
        {
            self.cancel_preview_render();
            let state = PreviewUiState::Unavailable {
                path: path.clone(),
                reason,
            };
            self.overlay = OverlayState::InlinePreview { path };
            self.preview_state = state.clone();
            return vec![
                HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state }),
                self.state_update_effect(),
                HostEffect::ResizePanel,
            ];
        }
        let generation = self.next_preview_render_gen();
        let loading = PreviewUiState::Loading { path: path.clone() };
        self.overlay = OverlayState::InlinePreview { path: path.clone() };
        self.preview_state = loading.clone();
        let query_opt = (!query.trim().is_empty()).then(|| query.trim().to_string());
        vec![
            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state: loading }),
            HostEffect::StartPreviewRender {
                generation,
                path,
                query: query_opt,
                sheet_index: 0,
                page: self.preview_pdf_page,
                locale: self.locale.clone(),
                floating: false,
                allow_cloud_download: false,
                debounce_ms: 0,
            },
            self.state_update_effect(),
            HostEffect::ResizePanel,
        ]
    }

    pub(super) fn open_inline_preview_for_path(
        &mut self,
        path: String,
        allow_cloud_download: bool,
    ) -> Vec<HostEffect> {
        self.open_inline_preview_with_debounce(path, allow_cloud_download, 0)
    }

    pub(super) fn open_inline_preview_with_debounce(
        &mut self,
        path: String,
        allow_cloud_download: bool,
        debounce_ms: u64,
    ) -> Vec<HostEffect> {
        if let Some(reason) =
            unsupported_quicklook_preview_reason_localized(Path::new(&path), &self.locale)
        {
            self.cancel_preview_render();
            let state = PreviewUiState::Unavailable {
                path: path.clone(),
                reason,
            };
            self.overlay = OverlayState::InlinePreview { path };
            self.preview_state = state.clone();
            return vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state,
            })];
        }
        let generation = self.next_preview_render_gen();
        let loading = PreviewUiState::Loading { path: path.clone() };
        self.overlay = OverlayState::InlinePreview { path: path.clone() };
        self.preview_state = loading.clone();
        let query = (!self.query.trim().is_empty()).then(|| self.query.trim().to_string());
        vec![
            HostEffect::SendToUi(HostToUi::InlinePreviewUpdate { state: loading }),
            HostEffect::StartPreviewRender {
                generation,
                path,
                query,
                sheet_index: self.preview_sheet_index,
                page: self.preview_pdf_page,
                locale: self.locale.clone(),
                floating: false,
                allow_cloud_download,
                debounce_ms,
            },
        ]
    }

    pub(super) fn begin_preview_hydration(
        &mut self,
        name: String,
        path: String,
        provider: String,
        floating: bool,
    ) -> Vec<HostEffect> {
        self.cancel_preview_hydration();
        let generation = self.preview_hydration_gen;
        let cancel = Arc::new(AtomicBool::new(false));
        self.preview_hydration_cancel = Arc::clone(&cancel);

        let downloading = PreviewUiState::Downloading {
            name: name.clone(),
            path: path.clone(),
            provider: provider.clone(),
            progress: Some(0),
        };
        let mut effects = if floating {
            self.floating_preview_state = downloading.clone();
            if self.floating_preview_from_explorer {
                self.floating_preview_open = true;
                vec![
                    HostEffect::ShowFloatingPreview(downloading),
                    self.floating_preview_update_effect(),
                ]
            } else {
                self.preview_state = downloading.clone();
                let mut list = vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                    state: downloading,
                })];
                if self.floating_preview_open {
                    list.push(self.floating_preview_update_effect());
                }
                list
            }
        } else {
            self.overlay = OverlayState::InlinePreview { path: path.clone() };
            self.preview_state = downloading.clone();
            vec![HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                state: downloading,
            })]
        };

        effects.push(HostEffect::StartPreviewHydration {
            generation,
            path,
            name,
            provider,
            floating,
            cancel,
        });
        effects
    }

    pub(super) fn refresh_inline_preview_for_selection(&mut self) -> Vec<HostEffect> {
        self.cancel_preview_hydration();
        let Some(path) = self.selected_preview_path() else {
            self.cancel_preview_render();
            self.overlay = OverlayState::None;
            self.preview_state = PreviewUiState::Hidden;
            return vec![
                HostEffect::SendToUi(HostToUi::InlinePreviewUpdate {
                    state: PreviewUiState::Hidden,
                }),
                self.state_update_effect(),
                HostEffect::ResizePanel,
            ];
        };
        self.preview_sheet_index = 0;
        self.preview_pdf_page = 0;
        self.open_inline_preview_with_debounce(path, false, 75)
    }

    pub(super) fn clipboard_item_preview_path(&self, row: &ResultRow) -> Option<String> {
        let item = self.clipboard.get_item(&row.id)?;
        if item.kind == "image" {
            item.file_path.clone()
        } else if item.kind == "files" {
            item.paths
                .first()
                .cloned()
                .or_else(|| item.file_path.clone())
        } else {
            None
        }
    }

    pub(super) fn selected_preview_path(&self) -> Option<String> {
        self.results
            .get(self.selected_index)
            .and_then(|row| match row.kind {
                ResultKind::File | ResultKind::QuickSwitchFolder => row.path.clone(),
                ResultKind::ClipboardItem => self.clipboard_item_preview_path(row),
                _ => None,
            })
    }

    pub(super) fn active_or_selected_preview_path(&self) -> Option<String> {
        match &self.overlay {
            OverlayState::InlinePreview { path } => Some(path.clone()),
            _ if self.floating_preview_from_explorer && self.floating_preview_open => {
                self.floating_preview_path()
            }
            _ => self.selected_preview_path().or_else(|| {
                self.floating_preview_open
                    .then(|| self.floating_preview_path())
                    .flatten()
            }),
        }
    }

    pub fn refresh_results(&mut self) {
        self.refresh_results_with_options(false, false);
    }

    pub(super) fn refresh_results_with_options(
        &mut self,
        cached_icons_only: bool,
        fast_lane_only: bool,
    ) {
        self.refresh_results_with_recent(cached_icons_only, fast_lane_only, None);
    }

    pub(super) fn refresh_results_with_recent(
        &mut self,
        cached_icons_only: bool,
        fast_lane_only: bool,
        preloaded_recent: Option<&[lumen::Hit]>,
    ) {
        if !self.is_active_image_search_query() {
            self.reset_image_search_pagination();
        }
        // When Explorer Find-As-You-Type is active on an unindexed local folder, serve
        // results directly from the bounded in-memory walk cache (zero cloud hydration).
        if let Some(unindexed_folder) = self.fayt_unindexed_folder.as_deref()
            && self.scope_stack.last().is_some_and(|scope| {
                crate::explorer_fayt::paths_equal_dir(
                    Path::new(&scope.path),
                    Path::new(unindexed_folder),
                )
            })
        {
            self.search_diagnostic = None;
            self.has_more_images = false;
            self.recent_files_pending_in_show = false;
            let mut rows = if let Some(cache) = self.fayt_unindexed_cache.as_ref()
                && crate::explorer_fayt::paths_equal_dir(&cache.root, Path::new(unindexed_folder))
            {
                crate::explorer_fayt::score_fayt_entries_with_sort(
                    &cache.entries,
                    &self.query,
                    self.file_sort,
                    40,
                )
            } else {
                Vec::new()
            };
            for row in &mut rows {
                if let Some(path) = row.path.as_deref() {
                    let is_dir = row.symbol.as_deref() == Some("folder");
                    row.icon_data_uri = if cached_icons_only {
                        self.file_icons.cached_icon_url_for_path(
                            path,
                            is_dir,
                            false,
                            &self.preview_registry,
                        )
                    } else {
                        self.file_icons.icon_url_for_path(
                            path,
                            is_dir,
                            false,
                            &self.preview_registry,
                        )
                    };
                }
            }
            self.results = rows;
            if self.results.is_empty() {
                self.selected_index = 0;
            } else if self.selected_index >= self.results.len() {
                self.selected_index = self.results.len() - 1;
            }
            self.bump_results_gen();
            return;
        }
        if let Some(tail) = self.clipboard_query_tail().map(str::to_string) {
            self.search_diagnostic = None;
            self.has_more_images = false;
            self.recent_files_pending_in_show = false;
            let is_zh = self.is_zh();
            let (effective, views) = self.compute_clipboard_views(&tail);
            self.results = views
                .into_iter()
                .map(|item| crate::search::clipboard_item_to_row(item, &effective.terms, is_zh))
                .collect();
            if self.results.is_empty() {
                self.selected_index = 0;
            } else if self.selected_index >= self.results.len() {
                self.selected_index = self.results.len() - 1;
            }
            self.bump_results_gen();
            return;
        }
        let state = QueryState {
            query: self.query.clone(),
            scope_stack: self.scope_stack.clone(),
            mode: self.mode.clone(),
        };
        let services = SearchServices {
            engine: &self.engine,
            apps: &self.apps,
            file_icons: &self.file_icons,
            settings: &self.settings,
            currency_rates: self.currency_store.snapshot(),
            snippets: &self.snippets,
            clipboard: &self.clipboard,
            bookmarks: &self.bookmarks,
            scripts: &self.scripts,
            captured_context: self.captured_context.as_deref(),
            resolved_locale: Some(self.locale.as_str()),
        };
        let (mut rows, diagnostic) = evaluate_search_with_diagnostics(
            &state,
            &services,
            SearchEvalOptions {
                cached_icons_only,
                fast_lane_only,
                include_semantic: false,
                frecency: Some(&self.frecency),
                browser_tabs: Some(&self.browser_tabs),
                now_ms: current_unix_ms(),
                image_limit: self.image_search_limit,
                file_sort: self.file_sort,
            },
        );
        self.search_diagnostic = diagnostic;
        if self.is_active_image_search_query() {
            if fast_lane_only {
                self.has_more_images = false;
            } else {
                let image_file_hits = rows.iter().filter(|r| r.kind == ResultKind::File).count();
                self.has_more_images =
                    crate::search::has_more_image_results(image_file_hits, self.image_search_limit);
            }
        } else {
            self.has_more_images = false;
        }

        self.recent_files_pending_in_show = false;
        if self.settings.show_recent_files
            && !self.is_clipboard_panel_mode()
            && self.active_dialog.is_none()
            && self.query.trim().is_empty()
            && self.scope_stack.is_empty()
            && !self.file_sort.is_explicit()
        {
            let recent_hits = if let Some(hits) = preloaded_recent {
                hits.to_vec()
            } else if fast_lane_only {
                match self.engine.recent_files_if_ready(5) {
                    Some(hits) => hits,
                    None => {
                        self.recent_files_pending_in_show = true;
                        Vec::new()
                    }
                }
            } else {
                self.engine.recent_files(5)
            };
            for hit in recent_hits {
                if rows
                    .iter()
                    .any(|r| r.path.as_deref() == Some(hit.path.as_str()))
                {
                    continue;
                }
                let icon_data_uri = if cached_icons_only {
                    self.file_icons.cached_icon_url_for_path(
                        &hit.path,
                        false,
                        false,
                        &self.preview_registry,
                    )
                } else {
                    self.file_icons.icon_url_for_path(
                        &hit.path,
                        false,
                        false,
                        &self.preview_registry,
                    )
                };
                rows.push(ResultRow {
                    id: format!("recent:{}", hit.path),
                    title: hit.name.clone(),
                    subtitle: hit.path.clone(),
                    path: Some(hit.path.clone()),
                    kind: ResultKind::File,
                    availability: Some(hit.availability.clone()),
                    category_badge: Some(
                        crate::i18n::t(&self.locale, "search.recent_section").to_string(),
                    ),
                    icon_data_uri,
                    symbol: Some("doc".to_string()),
                    snippet: None,
                    pdf_page: None,
                    has_preview: true,
                    highlight_ranges: Vec::new(),
                    mtime: hit.mtime,
                    size_bytes: hit.size_bytes,
                });
            }
            disambiguate_file_subtitles(&mut rows);
        }

        if self.active_dialog.is_some()
            && self.query.trim().is_empty()
            && self.scope_stack.is_empty()
            && !self.quick_switch_folders.is_empty()
        {
            let mut merged = Vec::new();
            for folder in &self.quick_switch_folders {
                let already_present = rows
                    .iter()
                    .any(|r| r.path.as_deref() == Some(folder.path.as_str()));
                if !already_present {
                    let icon_data_uri = if cached_icons_only {
                        self.file_icons.cached_icon_url_for_path(
                            &folder.path,
                            true,
                            false,
                            &self.preview_registry,
                        )
                    } else {
                        self.file_icons.icon_url_for_path(
                            &folder.path,
                            true,
                            false,
                            &self.preview_registry,
                        )
                    };
                    merged.push(ResultRow {
                        id: format!("qs:{}", folder.path),
                        title: folder.name.clone(),
                        subtitle: folder.path.clone(),
                        path: Some(folder.path.clone()),
                        kind: ResultKind::QuickSwitchFolder,
                        availability: Some("local".to_string()),
                        category_badge: Some(
                            crate::i18n::t(
                                &self.locale,
                                if folder.pinned {
                                    "window.pinned_f93121"
                                } else {
                                    "ui.folder_30baa2"
                                },
                            )
                            .to_string(),
                        ),
                        icon_data_uri,
                        symbol: Some("folder".to_string()),
                        snippet: None,
                        pdf_page: None,
                        has_preview: false,
                        highlight_ranges: Vec::new(),
                        mtime: None,
                        size_bytes: None,
                    });
                }
            }
            merged.extend(rows);
            rows = merged;
        }

        self.results = rows;
        self.bump_results_gen();
        if self.results.is_empty() {
            self.selected_index = 0;
        } else if self.selected_index >= self.results.len() {
            self.selected_index = self.results.len() - 1;
        }
    }

    pub(super) fn apply_migration_from_path(&mut self, path: &Path) -> Vec<HostEffect> {
        let mut bundle = match lumen::migrate::import_auto(path) {
            Ok(b) => b,
            Err(err) => {
                let msg = crate::i18n::t_fmt(
                    &self.locale,
                    "migration.error_invalid",
                    &[("reason", &err.to_string())],
                );
                return vec![toast_error(msg)];
            }
        };
        let _ = bundle.dedupe();
        let mut imported_snips = 0usize;
        let mut imported_quicklinks = 0usize;
        let mut imported_aliases = 0usize;
        let mut imported_scripts = 0usize;
        let mut skipped = 0usize;

        for snip in &bundle.snippets {
            let alias = if snip.keyword.trim().is_empty() {
                let cleaned: String = snip
                    .title
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .take(16)
                    .collect::<String>()
                    .to_ascii_lowercase();
                if cleaned.is_empty() {
                    format!("snip{}", imported_snips + 1)
                } else {
                    cleaned
                }
            } else {
                snip.keyword.trim().to_string()
            };
            if self
                .snippets
                .upsert(None, &snip.title, &alias, &snip.content, snip.pinned)
                .is_ok()
            {
                imported_snips += 1;
            } else {
                skipped += 1;
            }
        }

        for folder in &bundle.folder_aliases {
            let alias = folder.alias.trim().to_ascii_lowercase();
            let p = PathBuf::from(&folder.path);
            if !alias.is_empty() && !self.settings.folder_aliases.contains_key(&alias) && p.exists()
            {
                self.settings_mut().folder_aliases.insert(alias, p);
                imported_aliases += 1;
            } else {
                skipped += 1;
            }
        }

        if !bundle.scripts.is_empty()
            && let Some(scripts_dir) = self.settings.scripts_folder.as_ref()
            && scripts_dir.is_dir()
        {
            for sc in &bundle.scripts {
                let target = scripts_dir.join(&sc.filename);
                if target.exists() {
                    skipped += 1;
                    continue;
                }
                if std::fs::write(&target, &sc.content).is_ok() {
                    imported_scripts += 1;
                } else {
                    skipped += 1;
                }
            }
        } else {
            skipped += bundle.scripts.len();
        }

        for ql in &bundle.quicklinks {
            let Some(keyword) = normalize_quicklink_keyword(&ql.keyword) else {
                skipped += 1;
                continue;
            };
            let Ok(url_template) = validate_quicklink_url_template(&ql.url_template) else {
                skipped += 1;
                continue;
            };
            let duplicate = self.settings.custom_quicklinks.iter().any(|existing| {
                existing.keyword.eq_ignore_ascii_case(&keyword)
                    || existing.url_template == url_template
            });
            if duplicate {
                skipped += 1;
                continue;
            }
            if self
                .settings_mut()
                .upsert_custom_quicklink(None, &ql.name, &keyword, &url_template, false)
                .is_ok()
            {
                imported_quicklinks += 1;
            } else {
                skipped += 1;
            }
        }

        if !bundle.keybindings_windows.is_empty() {
            let settings = self.settings_mut();
            for (action_id, override_val) in &bundle.keybindings_windows {
                settings
                    .keybindings
                    .insert(action_id.clone(), override_val.clone());
            }
            settings.normalize();
        }

        let mut effects = self.persist_settings();
        self.refresh_results();
        effects.push(self.state_update_effect());
        effects.push(self.settings_snapshot_effect());
        let summary = crate::i18n::t_fmt(
            &self.locale,
            "migration.summary",
            &[
                ("snippets", &imported_snips.to_string()),
                ("quicklinks", &imported_quicklinks.to_string()),
                ("aliases", &imported_aliases.to_string()),
                ("scripts", &imported_scripts.to_string()),
                ("skipped", &skipped.to_string()),
            ],
        );
        effects.push(toast_info(summary));
        effects
    }

    pub(super) fn export_config_bundle_to_path(&self, target: &Path) -> Vec<HostEffect> {
        let out_path = if target.is_dir() {
            target.join("lumen-config-bundle.json")
        } else {
            target.to_path_buf()
        };
        let bundle = lumen::migrate::LumenConfigBundle {
            schema_version: lumen::migrate::BUNDLE_SCHEMA_VERSION,
            source: "lumen-windows".to_string(),
            snippets: self
                .snippets
                .all_views()
                .into_iter()
                .map(|s| lumen::migrate::MigratedSnippet {
                    title: s.title,
                    keyword: s.alias,
                    content: s.content,
                    pinned: s.pinned_to_home,
                })
                .collect(),
            quicklinks: self
                .settings
                .custom_quicklinks
                .iter()
                .map(|q| lumen::migrate::MigratedQuicklink {
                    name: q.name.clone(),
                    keyword: q.keyword.clone(),
                    url_template: q.url_template.clone(),
                })
                .collect(),
            folder_aliases: self
                .settings
                .folder_aliases
                .iter()
                .map(|(alias, p)| lumen::migrate::MigratedFolderAlias {
                    alias: alias.clone(),
                    path: p.to_string_lossy().into_owned(),
                })
                .collect(),
            scripts: Vec::new(),
            keybindings_macos: std::collections::BTreeMap::new(),
            keybindings_windows: self.settings.keybindings.clone(),
            warnings: Vec::new(),
        };
        match bundle
            .to_pretty_json()
            .and_then(|json| crate::security::write_private_atomic(&out_path, json.as_bytes()))
        {
            Ok(()) => {
                let path_str = out_path.to_string_lossy().into_owned();
                let msg = crate::i18n::t_fmt(
                    &self.locale,
                    "migration.export_success",
                    &[("path", &path_str)],
                );
                vec![toast_info(msg)]
            }
            Err(err) => {
                let msg = crate::i18n::t_fmt(
                    &self.locale,
                    "migration.error_invalid",
                    &[("reason", &err.to_string())],
                );
                vec![toast_error(msg)]
            }
        }
    }

    /// Builds a redacted, GitHub-Issue-ready plain-text diagnostic report on demand.
    ///
    /// Strictly read-only and never invokes cloud-placeholder hydration or emits user paths/queries.
    pub fn build_diagnostics_report(&self) -> String {
        use lumen_domain::diagnostics::{
            DiagnosticRow, DiagnosticSection, DiagnosticsReport, MAX_EXCERPT_BYTES,
            format_utc_iso8601, render_diagnostics_report,
        };

        let now_secs = current_unix_ms() / 1_000;
        let hw = cached_hardware_capability();
        let total_ram_gb = lumen::effective_memory_gib();
        let memory_tier = if total_ram_gb <= 10 {
            "Low (<=10 GiB)"
        } else if total_ram_gb <= 24 {
            "Balanced (<=24 GiB)"
        } else {
            "High (>24 GiB)"
        };
        let gpu_summary = {
            let gpu_name = hw.gpu_name.as_deref().unwrap_or("none detected");
            format!(
                "{gpu_name} (vram={} MiB, vulkan={}, backend={})",
                hw.vram_mb,
                if hw.vulkan_available { "yes" } else { "no" },
                hw.recommended_backend
            )
        };
        let mut cpu_features = Vec::new();
        if hw.avx2_available {
            cpu_features.push("AVX2".to_string());
        }

        let index_status = self.engine.cached_status();
        let mut index_rows = vec![
            DiagnosticRow::new(
                "File Indexing",
                if self.settings.file_indexing_enabled {
                    "enabled"
                } else {
                    "disabled"
                },
            ),
            DiagnosticRow::new("Ready", if index_status.ready { "yes" } else { "no" }),
            DiagnosticRow::new("Indexing", if index_status.indexing { "yes" } else { "no" }),
            DiagnosticRow::new(
                "Indexing Paused",
                if index_status.indexing_paused {
                    "yes"
                } else {
                    "no"
                },
            ),
            DiagnosticRow::new("Indexed Items", index_status.total_items.to_string()),
            DiagnosticRow::new("Indexed Documents", index_status.documents.to_string()),
            DiagnosticRow::new(
                "Documents Not Read",
                index_status.documents_not_read.to_string(),
            ),
            DiagnosticRow::new("Cloud Placeholders", index_status.placeholders.to_string()),
            DiagnosticRow::new(
                "Entries Unreadable",
                index_status.entries_unreadable.to_string(),
            ),
            DiagnosticRow::new("Unverified Entries", index_status.unverified.to_string()),
            DiagnosticRow::new("Watcher State", index_status.watcher_state.clone()),
            DiagnosticRow::new(
                "MFT Acceleration",
                format!(
                    "{} ({} NTFS volumes cached)",
                    if self.settings.mft_acceleration_enabled {
                        "enabled"
                    } else {
                        "disabled"
                    },
                    self.cached_mft_volumes.len()
                ),
            ),
        ];
        if let Some(err) = index_status.watcher_error.as_deref() {
            index_rows.push(DiagnosticRow::new("Watcher Error", err));
        }
        for vol in self.engine.volume_telemetry() {
            index_rows.push(DiagnosticRow::new(
                format!("Volume {} Build", vol.drive),
                format!(
                    "req={} eff={} phase={} ms={} enum={} idx={} skip={} unread={} replay={} full={} peak_ws={} fallback={} recovery={}",
                    vol.requested_engine,
                    vol.effective_engine,
                    vol.phase,
                    vol.elapsed_ms,
                    vol.enumerated,
                    vol.indexed,
                    vol.skipped,
                    vol.unreadable,
                    vol.replayed_changes,
                    vol.full_scan_count,
                    vol.peak_working_set_bytes,
                    vol.fallback_reason.as_deref().unwrap_or("none"),
                    vol.recovery_reason.as_deref().unwrap_or("none"),
                ),
            ));
        }
        if let Some(cov) = index_status.content_coverage.as_ref() {
            index_rows.push(DiagnosticRow::new(
                "Content Coverage",
                format!(
                    "checked={}/{}, pending={}, failed={}, running={}, paused={}",
                    cov.checked, cov.total, cov.pending, cov.failed, cov.running, cov.paused
                ),
            ));
            if let Some(err) = cov.error.as_deref() {
                index_rows.push(DiagnosticRow::new("Content Error", err));
            }
        }
        if let Some(cov) = index_status.semantic_coverage.as_ref() {
            index_rows.push(DiagnosticRow::new(
                "Semantic Coverage",
                format!(
                    "chunks={}/{}, skipped={}, pending={}, limited={}, backend={}",
                    cov.embedded_chunks,
                    cov.chunk_limit,
                    cov.skipped_chunks,
                    cov.pending,
                    cov.limited,
                    cov.backend_label
                ),
            ));
            if let Some(err) = cov.error.as_deref() {
                index_rows.push(DiagnosticRow::new("Semantic Error", err));
            }
        }
        if let Some(cov) = index_status.image_coverage.as_ref() {
            index_rows.push(DiagnosticRow::new(
                "Image Coverage",
                format!(
                    "vectors={}/{}, pending={}, limited={}, running={}",
                    cov.vectors, cov.vector_limit, cov.pending, cov.limited, cov.running
                ),
            ));
        }

        let env_rows = vec![
            DiagnosticRow::new("Global HotKey", self.hotkey_status.shortcut.clone()),
            DiagnosticRow::new(
                "Global HotKey Active",
                if self.hotkey_status.active {
                    "yes"
                } else {
                    "no"
                },
            ),
            DiagnosticRow::new(
                "Global HotKey Conflict",
                self.hotkey_status
                    .conflict
                    .as_deref()
                    .unwrap_or("none")
                    .to_string(),
            ),
            DiagnosticRow::new(
                "Clipboard HotKey",
                self.clipboard_hotkey_status
                    .as_ref()
                    .map(|s| s.shortcut.clone())
                    .unwrap_or_else(|| "none".to_string()),
            ),
            DiagnosticRow::new("Locale", self.locale.clone()),
            DiagnosticRow::new("Theme Mode", self.settings.theme_mode.clone()),
            DiagnosticRow::new(
                "Explorer QuickLook",
                if self.settings.explorer_quicklook_enabled {
                    "enabled"
                } else {
                    "disabled"
                },
            ),
            DiagnosticRow::new(
                "OCR Languages",
                format!("{} installed", self.cached_ocr_languages.len()),
            ),
        ];

        let gemma_home = self
            .cached_gemma_home
            .clone()
            .unwrap_or_else(|| inspect_gemma_home(&self.gemma_home_dir()));
        let (semantic_chunks, image_vectors) = self.cached_gemma_counts;
        let mut gemma_rows = vec![
            DiagnosticRow::new("Embedding Backend", self.settings.embedding_backend.clone()),
            DiagnosticRow::new(
                "Gemma Semantic Enabled",
                if self.settings.gemma_semantic_enabled {
                    "yes"
                } else {
                    "no"
                },
            ),
            DiagnosticRow::new("Gemma Mirror", self.settings.effective_gemma_mirror()),
            DiagnosticRow::new("Recommended Runtime", hw.recommended_backend.clone()),
            DiagnosticRow::new(
                "Assets Present",
                format!(
                    "model={}, projector={}, runtime={}",
                    gemma_home.has_model, gemma_home.has_projector, gemma_home.has_runtime
                ),
            ),
            DiagnosticRow::new(
                "Cached Vectors",
                format!("text_chunks={semantic_chunks}, images={image_vectors}"),
            ),
        ];
        if let Some(msg) = self.gemma_status_msg.as_deref() {
            gemma_rows.push(DiagnosticRow::new("Last Status", msg));
        }

        let channel_str = match self.settings.update_channel {
            UpdateChannel::Stable => "stable",
            UpdateChannel::Prerelease => "prerelease",
        };
        let updater_rows = vec![
            DiagnosticRow::new("Channel", channel_str),
            DiagnosticRow::new(
                "Auto Check",
                if self.settings.auto_check_updates {
                    "yes"
                } else {
                    "no"
                },
            ),
            DiagnosticRow::new("State", self.update_status.state.clone()),
            DiagnosticRow::new(
                "Latest Known Version",
                self.update_status
                    .latest_version
                    .as_deref()
                    .unwrap_or("none")
                    .to_string(),
            ),
            DiagnosticRow::new(
                "Last Error",
                self.update_status
                    .error
                    .as_deref()
                    .unwrap_or("none")
                    .to_string(),
            ),
        ];

        let home_hint = std::env::var("USERPROFILE")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| std::env::var("HOME").ok().filter(|s| !s.trim().is_empty()));
        let panic_log_tail = read_safe_tail(
            &self.data_dir.join("lumen-win-panic.log"),
            MAX_EXCERPT_BYTES,
        );

        let report = DiagnosticsReport {
            generated_at: format_utc_iso8601(now_secs),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            app_build: Self::app_build_number().to_string(),
            platform: "windows".to_string(),
            arch: std::env::consts::ARCH.to_string(),
            rosetta_translated: None,
            os_version: format!("Windows ({})", std::env::consts::ARCH),
            cpu_model: String::new(),
            cpu_cores: std::thread::available_parallelism()
                .ok()
                .map(|n| n.get() as u32),
            cpu_features,
            ram_mb: Some(total_ram_gb.saturating_mul(1024)),
            memory_tier: memory_tier.to_string(),
            gpu_summary: Some(gpu_summary),
            install_mode: Some(
                if crate::paths::is_portable() {
                    "portable"
                } else {
                    "standard"
                }
                .to_string(),
            ),
            home_hint,
            sections: vec![
                DiagnosticSection {
                    title: "Index & Watcher".to_string(),
                    rows: index_rows,
                },
                DiagnosticSection {
                    title: "HotKey & Environment".to_string(),
                    rows: env_rows,
                },
                DiagnosticSection {
                    title: "Offline Gemma & Embeddings".to_string(),
                    rows: gemma_rows,
                },
                DiagnosticSection {
                    title: "Updater".to_string(),
                    rows: updater_rows,
                },
            ],
            gemma_stderr_tail: lumen::gemma_last_runtime_stderr_excerpt(),
            panic_log_tail,
            events: self.diagnostics.snapshot(),
        };
        render_diagnostics_report(&report)
    }

    pub(super) fn export_diagnostics_report_to_path(&self, target: &Path) -> Vec<HostEffect> {
        let now_secs = current_unix_ms() / 1_000;
        let out_path = if target.is_dir() {
            target.join(lumen_domain::diagnostics::default_diagnostics_filename(
                now_secs,
            ))
        } else {
            target.to_path_buf()
        };
        let rendered = self.build_diagnostics_report();
        match crate::security::write_private_atomic(&out_path, rendered.as_bytes()) {
            Ok(()) => {
                let path_str = out_path.to_string_lossy().into_owned();
                let msg = if self.is_zh() {
                    format!("已导出脱敏诊断报告：{path_str}")
                } else {
                    format!("Exported redacted diagnostics report: {path_str}")
                };
                vec![toast_info(msg)]
            }
            Err(err) => {
                let msg = if self.is_zh() {
                    format!("导出诊断报告失败：{err}")
                } else {
                    format!("Failed to export diagnostics report: {err}")
                };
                vec![toast_error(msg)]
            }
        }
    }

    pub(super) fn persist_settings(&self) -> Vec<HostEffect> {
        if let Err(err) = self.settings.save(&self.settings_path) {
            vec![toast_error(if self.is_zh() {
                format!("保存设置失败：{err}")
            } else {
                format!("Failed to save settings: {err}")
            })]
        } else {
            Vec::new()
        }
    }

    fn clipboard_item_drag_paths(&self, raw_id: &str) -> Vec<PathBuf> {
        let trimmed = raw_id.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        let stripped = trimmed
            .strip_prefix("clipboard:")
            .or_else(|| trimmed.strip_prefix("clip:"))
            .unwrap_or(trimmed);
        let Some(item) = self
            .clipboard
            .get_item(trimmed)
            .or_else(|| self.clipboard.get_item(stripped))
        else {
            return Vec::new();
        };
        match item.kind.as_str() {
            "files" => {
                let mut out: Vec<PathBuf> = item
                    .paths
                    .iter()
                    .map(|p| p.trim())
                    .filter(|p| !p.is_empty())
                    .map(PathBuf::from)
                    .collect();
                if out.is_empty()
                    && let Some(fp) = item.file_path.as_deref().map(str::trim)
                    && !fp.is_empty()
                {
                    out.push(PathBuf::from(fp));
                }
                out
            }
            "image" => item
                .file_path
                .as_deref()
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(|p| vec![PathBuf::from(p)])
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    fn clipboard_row_drag_paths(&self, row: &ResultRow) -> Vec<PathBuf> {
        let from_store = self.clipboard_item_drag_paths(&row.id);
        if !from_store.is_empty() {
            return from_store;
        }
        // If the item exists in the store as plain text, do not treat its text snippet in `row.path`
        // as a filesystem path.
        let stripped = row
            .id
            .strip_prefix("clipboard:")
            .or_else(|| row.id.strip_prefix("clip:"))
            .unwrap_or(&row.id);
        if self
            .clipboard
            .get_item(&row.id)
            .or_else(|| self.clipboard.get_item(stripped))
            .is_some()
        {
            return Vec::new();
        }
        if matches!(row.symbol.as_deref(), Some("file" | "image"))
            && let Some(raw_target) = row.path.as_deref()
        {
            return raw_target
                .lines()
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(PathBuf::from)
                .collect();
        }
        Vec::new()
    }

    fn emit_validated_drag_effects(candidates: &[PathBuf]) -> Vec<HostEffect> {
        match crate::drag_drop::validate_draggable_local_files(candidates) {
            Ok(mut valid) if valid.len() == 1 => vec![HostEffect::StartFileDrag {
                path: valid.remove(0),
            }],
            Ok(valid) => vec![HostEffect::StartFilesDrag { paths: valid }],
            Err(err) => vec![toast_error(err.to_string())],
        }
    }

    pub(super) fn handle_start_file_drag(
        &self,
        index: usize,
        expected_id: Option<String>,
        results_gen: Option<u64>,
        paths: Vec<String>,
    ) -> Vec<HostEffect> {
        let placeholder_paths: HashSet<String> = self
            .results
            .iter()
            .filter(|r| r.availability.as_deref() == Some("placeholder"))
            .filter_map(|r| r.path.as_deref())
            .map(normalize_cmp_path)
            .collect();

        if expected_id.as_deref() == Some("multi-select-bar") && !paths.is_empty() {
            let mut candidates = Vec::new();
            let mut saw_placeholder = false;
            for raw in &paths {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if placeholder_paths.contains(&normalize_cmp_path(trimmed)) {
                    saw_placeholder = true;
                    continue;
                }
                candidates.push(PathBuf::from(trimmed));
            }
            if candidates.is_empty() {
                return if saw_placeholder {
                    vec![toast_error(
                        crate::i18n::t(self.locale(), "quicklinks.drag_cannot_cloud").to_string(),
                    )]
                } else {
                    Vec::new()
                };
            }
            return Self::emit_validated_drag_effects(&candidates);
        }

        let Some(resolved_index) =
            self.resolve_target_row_index(index, expected_id.as_deref(), results_gen)
        else {
            return Vec::new();
        };
        let Some(row) = self.results.get(resolved_index) else {
            return Vec::new();
        };
        if !matches!(row.kind, ResultKind::File | ResultKind::ClipboardItem) {
            return Vec::new();
        }

        if !paths.is_empty() {
            let mut candidates = Vec::new();
            let mut saw_placeholder = false;
            for raw in &paths {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if row.kind == ResultKind::ClipboardItem {
                    let clip_paths = self.clipboard_item_drag_paths(trimmed);
                    if !clip_paths.is_empty() {
                        for cp in clip_paths {
                            if placeholder_paths
                                .contains(&normalize_cmp_path(&cp.to_string_lossy()))
                            {
                                saw_placeholder = true;
                            } else {
                                candidates.push(cp);
                            }
                        }
                        continue;
                    }
                }
                if placeholder_paths.contains(&normalize_cmp_path(trimmed)) {
                    saw_placeholder = true;
                    continue;
                }
                candidates.push(PathBuf::from(trimmed));
            }
            if candidates.is_empty() {
                return if saw_placeholder {
                    vec![toast_error(
                        crate::i18n::t(self.locale(), "quicklinks.drag_cannot_cloud").to_string(),
                    )]
                } else {
                    Vec::new()
                };
            }
            return Self::emit_validated_drag_effects(&candidates);
        }

        match row.kind {
            ResultKind::File => {
                if row.availability.as_deref() == Some("placeholder") {
                    return vec![toast_error(
                        crate::i18n::t(self.locale(), "quicklinks.drag_cannot_cloud").to_string(),
                    )];
                }
                let Some(raw_path) = row.path.as_deref().map(str::trim).filter(|p| !p.is_empty())
                else {
                    return Vec::new();
                };
                match crate::drag_drop::validate_draggable_local_file(Path::new(raw_path)) {
                    Ok(clean_path) => vec![HostEffect::StartFileDrag { path: clean_path }],
                    Err(err) => vec![toast_error(err.to_string())],
                }
            }
            ResultKind::ClipboardItem => {
                let raw_candidates = self.clipboard_row_drag_paths(row);
                if raw_candidates.is_empty() {
                    return Vec::new();
                }
                let mut candidates = Vec::with_capacity(raw_candidates.len());
                let mut saw_placeholder = false;
                for cp in raw_candidates {
                    if placeholder_paths.contains(&normalize_cmp_path(&cp.to_string_lossy())) {
                        saw_placeholder = true;
                    } else {
                        candidates.push(cp);
                    }
                }
                if candidates.is_empty() {
                    return if saw_placeholder {
                        vec![toast_error(
                            crate::i18n::t(self.locale(), "quicklinks.drag_cannot_cloud")
                                .to_string(),
                        )]
                    } else {
                        Vec::new()
                    };
                }
                Self::emit_validated_drag_effects(&candidates)
            }
            _ => Vec::new(),
        }
    }

    pub(super) fn handle_save_custom_quicklink(
        &mut self,
        id: Option<String>,
        name: String,
        keyword: String,
        url_template: String,
        pinned: bool,
    ) -> Vec<HostEffect> {
        match self.settings_mut().upsert_custom_quicklink(
            id.as_deref(),
            &name,
            &keyword,
            &url_template,
            pinned,
        ) {
            Ok(saved) => {
                let mut effects = self.persist_settings();
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(crate::i18n::t_fmt(
                    self.locale(),
                    "quicklinks.saved_toast",
                    &[("keyword", &saved.keyword)],
                )));
                effects
            }
            Err(err) => vec![
                self.settings_snapshot_effect(),
                toast_error(err.to_string()),
            ],
        }
    }

    pub(super) fn handle_delete_custom_quicklink(&mut self, id: &str) -> Vec<HostEffect> {
        if self.settings_mut().delete_custom_quicklink(id) {
            let mut effects = self.persist_settings();
            self.refresh_results();
            effects.push(self.state_update_effect());
            effects.push(self.settings_snapshot_effect());
            effects.push(toast_info(
                crate::i18n::t(self.locale(), "quicklinks.deleted_toast").to_string(),
            ));
            effects
        } else {
            vec![toast_error(
                crate::i18n::t(self.locale(), "quicklinks.not_found").to_string(),
            )]
        }
    }

    pub(super) fn handle_toggle_custom_quicklink_pin(&mut self, id: &str) -> Vec<HostEffect> {
        match self.settings_mut().toggle_custom_quicklink_pin(id) {
            Some(pinned) => {
                let mut effects = self.persist_settings();
                self.refresh_results();
                effects.push(self.state_update_effect());
                effects.push(self.settings_snapshot_effect());
                let key = if pinned {
                    "quicklinks.pinned_toast"
                } else {
                    "quicklinks.unpinned_toast"
                };
                effects.push(toast_info(crate::i18n::t(self.locale(), key).to_string()));
                effects
            }
            None => vec![toast_error(
                crate::i18n::t(self.locale(), "quicklinks.not_found").to_string(),
            )],
        }
    }

    pub(super) fn handle_unpin_app(&mut self, path: &str) -> Vec<HostEffect> {
        if self.settings_mut().unpin_app(Path::new(path)) {
            let mut effects = self.persist_settings();
            self.refresh_results();
            effects.push(self.state_update_effect());
            effects.push(self.settings_snapshot_effect());
            effects.push(toast_info(
                crate::i18n::t(self.locale(), "apps.unpinned_toast").to_string(),
            ));
            effects
        } else {
            Vec::new()
        }
    }

    pub(super) fn dismiss_transient_state(&mut self) {
        self.cancel_preview_hydration();
        self.cancel_preview_render();
        self.cancel_ai_prompt();
        self.next_search_gen();
        self.query.clear();
        self.scope_stack.clear();
        self.mode = None;
        self.file_sort = lumen_domain::SearchSort::Relevance;
        self.file_sort_menu_open = false;
        self.reset_clipboard_search_state();
        self.selected_index = 0;
        self.reset_image_search_pagination();
        self.results.clear();
        self.bump_results_gen();
        self.pending_force_query_sync.store(true, Ordering::Release);
        self.captured_context = None;
        self.overlay = OverlayState::None;
        self.context_items.clear();
        self.context_menu_dialog = None;
        self.preview_state = PreviewUiState::Hidden;
        self.floating_preview_open = false;
        self.floating_preview_state = PreviewUiState::Hidden;
        self.floating_preview_from_explorer = false;
        self.ai_card_open = false;
        self.script_card_open = false;
        self.script_arg_prompt_open = false;
        self.ime_composing = false;
        self.active_dialog = None;
        self.quick_switch_folders.clear();
        self.show_generation = self.show_generation.wrapping_add(1).max(1);
        self.context_stripped_in_show = false;
        self.dialog_dismissed_in_show = false;
        self.cold_selection_retried_in_show = false;
        self.quick_tour_open = false;
        self.explorer_fayt_origin = None;
        self.fayt_unindexed_folder = None;
        self.fayt_unindexed_cache = None;
        self.fayt_walk_cancel.store(true, Ordering::Release);
    }

    pub(super) fn activate_snippet_by_id(&mut self, id: &str) -> Vec<HostEffect> {
        let Some(snippet) = self.snippets.get(id).cloned() else {
            return vec![toast_error(self.t("未找到该短语", "Snippet not found"))];
        };
        let safe_clip = read_safe_clipboard_for_snippet();
        let expanded = expand_template_now(&snippet.content, safe_clip.as_deref());
        let _ = self.snippets.note_used(id);
        let target_hwnd = self.last_foreground_hwnd;
        self.dismiss_transient_state();
        vec![
            HostEffect::PasteText {
                clip_ids: vec![],
                text: expanded,
                target_hwnd,
            },
            HostEffect::HideFloatingPreview,
            HostEffect::HidePanel,
            self.state_update_effect(),
            self.settings_snapshot_effect(),
        ]
    }

    pub(super) fn paste_clips(
        &mut self,
        ids: Vec<String>,
        generation: u64,
        reopen: bool,
    ) -> Vec<HostEffect> {
        if !self.is_clipboard_panel_mode() || generation != self.results_gen || ids.is_empty() {
            return Vec::new();
        }
        let clips: Vec<_> = self
            .results
            .iter()
            .filter(|row| ids.contains(&row.id))
            .filter_map(|row| self.clipboard.get_item(&row.id))
            .collect();
        if clips.len() != ids.len() {
            return Vec::new();
        }
        if clips.len() > 1 && clips.iter().any(|clip| clip.kind == "image") {
            let clips = clips.into_iter().cloned().collect();
            let target_hwnd = self.last_foreground_hwnd;
            self.mark_clipboard_consumed_or_stripped();
            if !reopen {
                self.dismiss_transient_state();
            }
            return vec![HostEffect::PasteMixed {
                clips,
                target_hwnd,
                reopen,
            }];
        }
        let mut item = clips[0].clone();
        if clips.len() > 1 {
            let mut parts = Vec::new();
            let as_text = clips.iter().any(|clip| clip.kind == "text");
            for clip in clips {
                if !clip.paths.is_empty() {
                    parts.extend(clip.paths.iter().cloned());
                } else if let Some(value) = clip.text.as_ref().or(clip.file_path.as_ref()) {
                    parts.push(value.clone());
                } else {
                    return Vec::new();
                }
            }
            if as_text {
                item.kind = "text".into();
                item.text = Some(parts.join("\r\n"));
            } else {
                item.kind = "files".into();
                item.paths = parts;
            }
        }
        self.mark_clipboard_consumed_or_stripped();
        if reopen {
            return vec![HostEffect::PasteAndReturn {
                clip_ids: ids,
                item,
                target_hwnd: self.last_foreground_hwnd,
            }];
        }
        self.dismiss_transient_state();
        vec![HostEffect::PasteClipboardItem {
            clip_ids: ids,
            item,
            target_hwnd: self.last_foreground_hwnd,
        }]
    }

    pub(super) fn finish_clipboard_removal(
        &mut self,
        cleanup_count: Option<usize>,
    ) -> Vec<HostEffect> {
        if let Err(err) = self.save_clipboard_and_flush() {
            let message = if self.is_zh() {
                format!("保存剪贴板历史失败：{err}")
            } else {
                format!("Failed to save clipboard: {err}")
            };
            return if cleanup_count.is_some() {
                vec![
                    HostEffect::SendToSettings(HostToUi::Toast {
                        message,
                        is_error: true,
                    }),
                    self.settings_snapshot_effect(),
                ]
            } else {
                vec![toast_error(message)]
            };
        }
        self.note_clipboard_vectors_mutated();
        self.prune_clipboard_vectors_to_live();
        self.refresh_results();
        let mut effects = vec![self.state_update_effect(), self.settings_snapshot_effect()];
        if let Some(count) = cleanup_count {
            let message = if self.is_zh() {
                format!("已清理 {count} 条记录")
            } else {
                format!("Removed {count} clips")
            };
            effects.push(HostEffect::SendToSettings(HostToUi::Toast {
                message,
                is_error: false,
            }));
        }
        effects
    }

    pub(super) fn handle_set_clipboard_feedback(
        &mut self,
        sound: bool,
        hud: bool,
    ) -> Vec<HostEffect> {
        self.settings_mut().set_clipboard_feedback(sound, hud);
        let mut effects = self.persist_settings();
        effects.push(self.settings_snapshot_effect());
        effects
    }

    pub(super) fn handle_clipboard_action(
        &mut self,
        action: &str,
        id: Option<String>,
    ) -> Vec<HostEffect> {
        match action.trim() {
            "paste" => {
                let Some(target_id) = id else {
                    return vec![toast_error(
                        self.t("缺少剪贴板条目 ID", "Missing clipboard item ID"),
                    )];
                };
                if let Some(item) = self
                    .clipboard
                    .get_item(&target_id)
                    .filter(|i| i.kind != "text")
                    .cloned()
                {
                    self.mark_clipboard_consumed_or_stripped();
                    let target_hwnd = self.last_foreground_hwnd;
                    self.dismiss_transient_state();
                    return vec![
                        HostEffect::PasteClipboardItem {
                            clip_ids: vec![item.id.clone()],
                            item,
                            target_hwnd,
                        },
                        HostEffect::HideFloatingPreview,
                        HostEffect::HidePanel,
                        self.state_update_effect(),
                        self.settings_snapshot_effect(),
                    ];
                }
                let Some(text) = self.clipboard.get_text(&target_id).map(str::to_string) else {
                    return vec![toast_error(
                        self.t("该剪贴板条目已不存在", "Clipboard entry no longer exists"),
                    )];
                };
                self.mark_clipboard_consumed_or_stripped();
                let target_hwnd = self.last_foreground_hwnd;
                self.dismiss_transient_state();
                vec![
                    HostEffect::PasteText {
                        clip_ids: vec![target_id],
                        text,
                        target_hwnd,
                    },
                    HostEffect::HideFloatingPreview,
                    HostEffect::HidePanel,
                    self.state_update_effect(),
                    self.settings_snapshot_effect(),
                ]
            }
            "copy" => {
                let Some(target_id) = id else {
                    return vec![toast_error(
                        self.t("缺少剪贴板条目 ID", "Missing clipboard item ID"),
                    )];
                };
                let toast_msg = self
                    .t("已复制到剪贴板", "Copied clipboard entry")
                    .to_string();
                if let Some(item) = self
                    .clipboard
                    .get_item(&target_id)
                    .filter(|i| i.kind != "text")
                    .cloned()
                {
                    self.mark_clipboard_consumed_or_stripped();
                    return vec![HostEffect::CopyClipboardItem {
                        item,
                        toast_message: Some(toast_msg),
                    }];
                }
                let Some(text) = self.clipboard.get_text(&target_id).map(str::to_string) else {
                    return vec![toast_error(
                        self.t("该剪贴板条目已不存在", "Clipboard entry no longer exists"),
                    )];
                };
                self.mark_clipboard_consumed_or_stripped();
                vec![HostEffect::CopyText {
                    text,
                    toast_message: Some(toast_msg),
                }]
            }
            "pin" | "unpin" | "toggle_pin" => {
                let Some(target_id) = id else {
                    return vec![toast_error(
                        self.t("缺少剪贴板条目 ID", "Missing clipboard item ID"),
                    )];
                };
                let found = if action == "toggle_pin" {
                    self.clipboard.toggle_pin(&target_id).is_some()
                } else {
                    let desired = action == "pin";
                    if let Some(item) = self.clipboard.items.iter_mut().find(|i| i.id == target_id)
                    {
                        item.pinned = desired;
                        if desired {
                            item.expires_at_ms = None;
                        }
                        true
                    } else {
                        false
                    }
                };
                if !found {
                    return vec![toast_error(
                        self.t("未找到该剪贴板条目", "Clipboard entry not found"),
                    )];
                }
                if let Err(err) = self.save_clipboard_and_flush() {
                    return vec![toast_error(if self.is_zh() {
                        format!("保存剪贴板历史失败：{err}")
                    } else {
                        format!("Failed to save clipboard: {err}")
                    })];
                }
                self.refresh_results();
                vec![
                    HostEffect::ArmClipboardExpiryTimer(self.next_clipboard_expiry_ms()),
                    self.state_update_effect(),
                    self.settings_snapshot_effect(),
                ]
            }
            "ocr" => {
                let Some(target_id) = id.filter(|s| !s.trim().is_empty()) else {
                    return vec![toast_error(
                        crate::i18n::t(self.locale(), "clipboard.ocr.failed").to_string(),
                    )];
                };
                let Some(item) = self.clipboard.get_item(&target_id) else {
                    return vec![toast_error(
                        self.t("未找到该剪贴板条目", "Clipboard entry not found"),
                    )];
                };
                let Some(image_path) = item.resolve_ocr_image_path() else {
                    return vec![toast_error(
                        crate::i18n::t(self.locale(), "clipboard.ocr.failed").to_string(),
                    )];
                };
                if is_path_cloud_placeholder_or_disallowed(&image_path) {
                    return vec![toast_error(
                        crate::i18n::t(self.locale(), "clipboard.ocr.failed").to_string(),
                    )];
                }
                let Ok(meta) = fs::symlink_metadata(&image_path) else {
                    return vec![toast_error(
                        crate::i18n::t(self.locale(), "clipboard.ocr.failed").to_string(),
                    )];
                };
                if meta.file_type().is_symlink()
                    || !meta.is_file()
                    || meta.len() == 0
                    || meta.len() > MAX_IMAGE_PNG_BYTES as u64
                {
                    return vec![toast_error(
                        crate::i18n::t(self.locale(), "clipboard.ocr.failed").to_string(),
                    )];
                }
                vec![HostEffect::RunClipboardOcr {
                    clip_id: item.id.clone(),
                    image_path,
                }]
            }
            "delete" => {
                let Some(target_id) = id else {
                    return vec![toast_error(
                        self.t("缺少剪贴板条目 ID", "Missing clipboard item ID"),
                    )];
                };
                if !self.clipboard.delete(&target_id) {
                    return Vec::new();
                }
                self.finish_clipboard_removal(None)
            }
            "clear_all" => {
                self.cancel_clipboard_backfill();
                self.clipboard.clear_all();
                self.clear_all_clipboard_vectors();
                self.mark_clipboard_consumed_or_stripped();
                if matches!(
                    self.captured_context.as_deref(),
                    Some(CapturedContext::ClipboardText { .. })
                ) {
                    self.captured_context = None;
                }
                if let Err(err) = self.save_clipboard_and_flush() {
                    return vec![toast_error(if self.is_zh() {
                        format!("保存剪贴板历史失败：{err}")
                    } else {
                        format!("Failed to save clipboard: {err}")
                    })];
                }
                self.refresh_results();
                vec![
                    self.state_update_effect(),
                    self.settings_snapshot_effect(),
                    toast_info(self.t("已清空剪贴板历史", "Cleared clipboard history")),
                ]
            }
            "clear" | "clear_unpinned" => {
                self.clipboard.clear_unpinned();
                self.note_clipboard_vectors_mutated();
                self.prune_clipboard_vectors_to_live();
                if let Err(err) = self.save_clipboard_and_flush() {
                    return vec![toast_error(if self.is_zh() {
                        format!("保存剪贴板历史失败：{err}")
                    } else {
                        format!("Failed to save clipboard: {err}")
                    })];
                }
                self.refresh_results();
                vec![
                    self.state_update_effect(),
                    self.settings_snapshot_effect(),
                    toast_info(self.t(
                        "已清空未置顶的剪贴板条目",
                        "Cleared unpinned clipboard entries",
                    )),
                ]
            }
            other => vec![toast_error(if self.is_zh() {
                format!("不支持的剪贴板操作：{other}")
            } else {
                format!("Unsupported clipboard action: {other}")
            })],
        }
    }

    pub(super) fn handle_clipboard_edit_text(&mut self, id: &str, text: &str) -> Vec<HostEffect> {
        match self.clipboard.update_text(id, text) {
            Ok(Some(updated)) => {
                if let Err(err) = self.save_clipboard_and_flush() {
                    return vec![toast_error(if self.is_zh() {
                        format!("保存剪贴板历史失败：{err}")
                    } else {
                        format!("Failed to save clipboard: {err}")
                    })];
                }
                self.prune_clipboard_vectors_to_live();
                self.refresh_results();
                if let Some(pos) = self.results.iter().position(|r| r.id == updated.id) {
                    self.selected_index = pos;
                }
                let mut effects = vec![
                    self.state_update_effect(),
                    self.settings_snapshot_effect(),
                    toast_info(self.t("已保存剪贴板修改", "Saved clipboard edit")),
                ];
                if updated.is_sensitive_for_indexing() {
                    self.note_clipboard_vectors_mutated();
                    self.delete_clipboard_vectors_for_ids(std::slice::from_ref(&updated.id));
                } else {
                    let (_, allow_text_semantic, _, _) = self.clipboard_capabilities();
                    if allow_text_semantic
                        && let Some(new_text) = updated.text.clone()
                        && !new_text.trim().is_empty()
                    {
                        let digest = updated.vector_digest();
                        effects.push(HostEffect::IndexClipboardTexts {
                            vectors_db: self.clipboard_vectors_db_path(),
                            items: vec![lumen::clipboard_index::ClipboardTextInput {
                                id: updated.id,
                                digest,
                                text: new_text,
                                sensitive: false,
                            }],
                        });
                    }
                }
                effects
            }
            Ok(None) => vec![toast_error(
                self.t("未找到该剪贴板条目", "Clipboard entry not found"),
            )],
            Err(reason) => {
                let msg = if reason.contains("only text") {
                    self.t(
                        "仅文本类型的剪贴板条目支持编辑",
                        "Only text clipboard items can be edited",
                    )
                } else {
                    self.t("剪贴板文本不能为空", "Clipboard text cannot be empty")
                };
                vec![toast_error(msg)]
            }
        }
    }

    pub(super) fn handle_clipboard_merge(
        &mut self,
        ids: &[String],
        separator: &str,
        copy_after: bool,
    ) -> Vec<HostEffect> {
        let Some(merged) = self.clipboard.merge_texts(ids, separator) else {
            return vec![toast_error(self.t(
                "请至少选择 2 条文本剪贴板记录进行合并",
                "Select at least 2 text clipboard entries to merge",
            ))];
        };
        if let Err(err) = self.save_clipboard_and_flush() {
            return vec![toast_error(if self.is_zh() {
                format!("保存剪贴板历史失败：{err}")
            } else {
                format!("Failed to save clipboard: {err}")
            })];
        }
        self.note_clipboard_vectors_mutated();
        self.prune_clipboard_vectors_to_live();
        self.refresh_results();
        if let Some(pos) = self.results.iter().position(|r| r.id == merged.id) {
            self.selected_index = pos;
        }
        let mut effects = vec![self.state_update_effect(), self.settings_snapshot_effect()];
        if !merged.is_sensitive_for_indexing() {
            let (_, allow_text_semantic, _, _) = self.clipboard_capabilities();
            if allow_text_semantic
                && let Some(merged_text) = merged.text.clone()
                && !merged_text.trim().is_empty()
            {
                effects.push(HostEffect::IndexClipboardTexts {
                    vectors_db: self.clipboard_vectors_db_path(),
                    items: vec![lumen::clipboard_index::ClipboardTextInput {
                        id: merged.id.clone(),
                        digest: merged.vector_digest(),
                        text: merged_text,
                        sensitive: false,
                    }],
                });
            }
        }
        if copy_after {
            self.mark_clipboard_consumed_or_stripped();
            effects.push(HostEffect::CopyText {
                text: merged.text.unwrap_or_default(),
                toast_message: Some(
                    self.t("已合并并复制到剪贴板", "Merged and copied to clipboard")
                        .to_string(),
                ),
            });
        } else {
            effects.push(toast_info(
                self.t("已合并剪贴板条目", "Merged clipboard entries"),
            ));
        }
        effects
    }

    pub(super) fn handle_clipboard_delete_many(&mut self, ids: &[String]) -> Vec<HostEffect> {
        let removed = self.clipboard.delete_many(ids);
        if removed == 0 {
            return Vec::new();
        }
        self.note_clipboard_vectors_mutated();
        self.delete_clipboard_vectors_for_ids(ids);
        if let Err(err) = self.save_clipboard_and_flush() {
            return vec![toast_error(if self.is_zh() {
                format!("保存剪贴板历史失败：{err}")
            } else {
                format!("Failed to save clipboard: {err}")
            })];
        }
        self.refresh_results();
        vec![
            HostEffect::ArmClipboardExpiryTimer(self.next_clipboard_expiry_ms()),
            self.state_update_effect(),
            self.settings_snapshot_effect(),
            toast_info(if self.is_zh() {
                format!("已删除 {removed} 条剪贴板记录")
            } else {
                format!("Deleted {removed} clipboard entries")
            }),
        ]
    }

    pub(super) fn handle_browser_tab_action(
        &mut self,
        action: &str,
        row_id: &str,
        fallback_title: &str,
        fallback_url: Option<&str>,
    ) -> Vec<HostEffect> {
        if matches!(row_id, "" | "tab:empty" | "tab:loading") {
            return Vec::new();
        }
        let target = if let Some(pt) = self.browser_tabs.find_by_row_id(row_id) {
            BrowserTabTarget::from_platform_tab(&pt)
        } else if let Some(mut parsed) =
            BrowserTabTarget::from_row_fields(row_id, fallback_title, fallback_url)
        {
            if parsed.title.is_empty()
                && let Some(row) = self.results.iter().find(|r| r.id == row_id)
            {
                parsed.title = row.title.clone();
                if parsed.url.is_empty()
                    && let Some(u) = row.path.as_deref()
                {
                    parsed.url = u.to_string();
                }
            }
            parsed
        } else {
            return vec![toast_error(
                self.t("未找到目标浏览器标签页", "Browser tab not found"),
            )];
        };

        match action {
            "activate" => {
                self.dismiss_transient_state();
                vec![
                    HostEffect::HideFloatingPreview,
                    HostEffect::HidePanel,
                    self.state_update_effect(),
                    HostEffect::ExecuteBrowserTabAction {
                        action: "activate".to_string(),
                        target,
                    },
                ]
            }
            "close" => {
                self.browser_tabs.invalidate();
                self.results.retain(|r| r.id != row_id);
                self.bump_results_gen();
                if self.results.is_empty() {
                    self.selected_index = 0;
                } else if self.selected_index >= self.results.len() {
                    self.selected_index = self.results.len() - 1;
                }
                vec![
                    HostEffect::ExecuteBrowserTabAction {
                        action: "close".to_string(),
                        target,
                    },
                    self.state_update_effect(),
                    HostEffect::ResizePanel,
                ]
            }
            "copy_url" => {
                if !target.url.trim().is_empty() {
                    let url = target.url.trim().to_string();
                    let toast = format_copied_toast(&url, self.is_zh());
                    self.mark_clipboard_consumed_or_stripped();
                    return vec![
                        HostEffect::CopyText {
                            text: url,
                            toast_message: Some(toast),
                        },
                        self.state_update_effect(),
                    ];
                }
                vec![HostEffect::ExecuteBrowserTabAction {
                    action: "copy_url".to_string(),
                    target,
                }]
            }
            "copy_markdown" => {
                if !target.url.trim().is_empty() {
                    let md = format_tab_markdown_or_title(&target.title, &target.url);
                    let toast = format_copied_toast(&md, self.is_zh());
                    self.mark_clipboard_consumed_or_stripped();
                    return vec![
                        HostEffect::CopyText {
                            text: md,
                            toast_message: Some(toast),
                        },
                        self.state_update_effect(),
                    ];
                }
                vec![HostEffect::ExecuteBrowserTabAction {
                    action: "copy_markdown".to_string(),
                    target,
                }]
            }
            other => vec![toast_error(format!("Unsupported tab action: {other}"))],
        }
    }

    pub(super) fn handle_volume_action(&mut self, action: &str, path: &str) -> Vec<HostEffect> {
        match action.trim() {
            "index" => vec![HostEffect::IndexExternalVolume(PathBuf::from(path))],
            "forget" => match self.engine.forget_external_volume(Path::new(path)) {
                Ok(()) => {
                    self.cached_external_volumes = None;
                    self.refresh_results();
                    vec![
                        self.state_update_effect(),
                        self.settings_snapshot_effect(),
                        toast_info(self.t("已移除卷索引", "Removed volume index")),
                    ]
                }
                Err(err) => vec![toast_error(err.to_string())],
            },
            other => vec![toast_error(if self.is_zh() {
                format!("不支持的卷操作：{other}")
            } else {
                format!("Unsupported volume action: {other}")
            })],
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn handle_save_ai_provider(
        &mut self,
        id: Option<String>,
        name: String,
        base_url: String,
        model: String,
        api_format: Option<String>,
        api_key: Option<String>,
        clear_api_key: bool,
        set_active: bool,
    ) -> Vec<HostEffect> {
        if name.trim().is_empty() || base_url.trim().is_empty() {
            return vec![toast_error(self.t(
                "请填写服务商名称和 API Base URL",
                "Provider name and API base URL are required",
            ))];
        }
        let policy = lumen::LocalHttpPolicy::from_allow_lan(self.settings.allow_lan_http);
        if let Err(err) = validate_endpoint_syntax_with_policy(&base_url, policy) {
            return vec![toast_error(err.to_string())];
        }
        let saved = self.settings_mut().upsert_ai_provider(
            id.as_deref(),
            &name,
            &base_url,
            &model,
            api_format.as_deref(),
            set_active,
        );
        let secret_key = ai_provider_secret_key(&saved.id);
        if clear_api_key {
            if let Err(err) = self.secrets.remove_secret(&secret_key) {
                return vec![toast_error(if self.is_zh() {
                    format!("清除 API 密钥失败：{err}")
                } else {
                    format!("Failed to clear API key: {err}")
                })];
            }
        } else if let Some(key_val) = api_key.as_deref().map(str::trim).filter(|s| !s.is_empty())
            && let Err(err) = self.secrets.set_secret(&secret_key, key_val)
        {
            return vec![toast_error(if self.is_zh() {
                format!("加密保存 API 密钥失败：{err}")
            } else {
                format!("Failed to encrypt API key: {err}")
            })];
        }

        let mut effects = self.persist_settings();
        effects.push(self.settings_snapshot_effect());
        effects.push(toast_info(if self.is_zh() {
            format!("已保存 AI 服务商 '{}'", saved.name)
        } else {
            format!("Saved AI provider '{}'", saved.name)
        }));
        effects
    }

    pub(super) fn handle_test_ai_provider(&self, id: &str) -> Vec<HostEffect> {
        let Some(provider) = self
            .settings
            .ai_providers
            .iter()
            .find(|p| p.id == id)
            .cloned()
        else {
            return vec![toast_error(
                self.t("未找到该 AI 服务商", "AI provider not found"),
            )];
        };
        let api_key = match self
            .secrets
            .get_secret(&ai_provider_secret_key(&provider.id))
        {
            Ok(k) => k,
            Err(err) => {
                return vec![toast_error(if self.is_zh() {
                    format!("读取 API 密钥失败：{err}")
                } else {
                    format!("Failed to read API key: {err}")
                })];
            }
        };
        vec![HostEffect::TestAiProvider {
            provider_name: provider.name,
            base_url: provider.base_url,
            model: provider.model,
            api_key,
        }]
    }

    pub(super) fn find_secret_for_base_url(&self, base_url: &str) -> Option<String> {
        let normalized = base_url.trim().trim_end_matches('/');
        let prov = self
            .settings
            .ai_providers
            .iter()
            .find(|p| p.base_url.eq_ignore_ascii_case(normalized))?;
        self.secrets
            .get_secret(&ai_provider_secret_key(&prov.id))
            .ok()
            .flatten()
    }

    pub(super) fn handle_discover_mira(&self, base_url: Option<String>) -> Vec<HostEffect> {
        let clean_url = base_url
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let policy = lumen_net::LocalHttpPolicy::from_allow_lan(self.settings.allow_lan_http);
        let queue = Arc::clone(&self.pending_async_replies);
        let _ = std::thread::Builder::new()
            .name("lumen-win-mira-discover".to_string())
            .spawn(move || {
                let msg = match lumen_net::discover_mira(
                    clean_url.as_deref(),
                    policy,
                    lumen_net::DEFAULT_MIRA_DISCOVERY_TIMEOUT,
                ) {
                    Ok(disc) => HostToUi::MiraDiscoveryResult {
                        ok: true,
                        version: Some(disc.version),
                        openai_base_url: Some(disc.openai_base_url),
                        auth_required: disc.auth_required,
                        local_models: disc.local_models,
                        cloud_providers: disc.cloud_providers,
                        error: None,
                    },
                    Err(err) => HostToUi::MiraDiscoveryResult {
                        ok: false,
                        version: None,
                        openai_base_url: None,
                        auth_required: false,
                        local_models: 0,
                        cloud_providers: 0,
                        error: Some(format!("{err:#}")),
                    },
                };
                if let Ok(mut guard) = queue.lock() {
                    guard.push(super::state::PendingAsyncUiReply::Settings(msg));
                }
                crate::agent_window::notify_async_reply_ready();
            });
        Vec::new()
    }

    pub(super) fn handle_fetch_provider_models(&self, provider_id: String) -> Vec<HostEffect> {
        let trimmed_id = provider_id.trim();
        let Some(provider) = self
            .settings
            .ai_providers
            .iter()
            .find(|p| p.id == trimmed_id)
            .cloned()
        else {
            return vec![HostEffect::SendToAgent(HostToUi::ProviderModelsResult {
                provider_id,
                models: Vec::new(),
                error: Some(
                    self.t("未找到该 AI 服务商", "AI provider not found")
                        .to_string(),
                ),
            })];
        };
        let api_key = self
            .secrets
            .get_secret(&ai_provider_secret_key(&provider.id))
            .ok()
            .flatten();
        let policy = lumen_net::LocalHttpPolicy::from_allow_lan(self.settings.allow_lan_http);
        let queue = Arc::clone(&self.pending_async_replies);
        let pid = provider.id.clone();
        let base_url = provider.base_url.clone();
        let _ = std::thread::Builder::new()
            .name("lumen-win-provider-models".to_string())
            .spawn(move || {
                let msg = match crate::translation::list_models_with_policy(
                    &base_url,
                    api_key.as_deref(),
                    policy,
                ) {
                    Ok(models) => HostToUi::ProviderModelsResult {
                        provider_id: pid,
                        models,
                        error: None,
                    },
                    Err(err) => HostToUi::ProviderModelsResult {
                        provider_id: pid,
                        models: Vec::new(),
                        error: Some(err.to_string()),
                    },
                };
                if let Ok(mut guard) = queue.lock() {
                    guard.push(super::state::PendingAsyncUiReply::Agent(msg));
                }
                crate::agent_window::notify_async_reply_ready();
            });
        Vec::new()
    }

    pub(super) fn handle_set_web_search_config(
        &mut self,
        enabled: bool,
        provider: String,
        base_url: String,
        allow_fetch: bool,
        api_key: Option<String>,
        clear_api_key: bool,
    ) -> Vec<HostEffect> {
        let normalized_provider = crate::settings::normalize_web_search_provider(&provider);
        let trimmed_url = base_url.trim();
        if enabled && normalized_provider == "searxng" && trimmed_url.is_empty() {
            return vec![
                toast_error(self.t(
                    "使用 SearXNG 搜索源时请填写搜索服务地址",
                    "Search endpoint URL is required when SearXNG is selected",
                )),
                self.settings_snapshot_effect(),
            ];
        }
        if !trimmed_url.is_empty() {
            let policy = lumen::LocalHttpPolicy::from_allow_lan(self.settings.allow_lan_http);
            if let Err(err) = validate_endpoint_syntax_with_policy(trimmed_url, policy) {
                return vec![
                    toast_error(err.to_string()),
                    self.settings_snapshot_effect(),
                ];
            }
        }
        if clear_api_key {
            if let Err(err) = self
                .secrets
                .remove_secret(crate::settings::WEB_SEARCH_SECRET_KEY)
            {
                return vec![toast_error(if self.is_zh() {
                    format!("清除搜索 API 密钥失败：{err}")
                } else {
                    format!("Failed to clear search API key: {err}")
                })];
            }
        } else if let Some(key_val) = api_key.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if let Err(err) = lumen_net::validate_api_key(key_val) {
                return vec![
                    toast_error(err.to_string()),
                    self.settings_snapshot_effect(),
                ];
            }
            if let Err(err) = self
                .secrets
                .set_secret(crate::settings::WEB_SEARCH_SECRET_KEY, key_val)
            {
                return vec![toast_error(if self.is_zh() {
                    format!("加密保存搜索 API 密钥失败：{err}")
                } else {
                    format!("Failed to encrypt search API key: {err}")
                })];
            }
        }

        self.settings_mut().set_web_search_config(
            enabled,
            normalized_provider,
            trimmed_url,
            allow_fetch,
        );
        let mut effects = self.persist_settings();
        effects.push(self.settings_snapshot_effect());
        effects.push(toast_info(self.t(
            "已保存 Agent 联网搜索设置",
            "Saved Agent web search settings",
        )));
        effects
    }

    pub(super) fn handle_run_ai_prompt(
        &mut self,
        mode: String,
        text: String,
        target_lang: Option<String>,
    ) -> Vec<HostEffect> {
        let is_tr = matches!(
            mode.trim().to_ascii_lowercase().as_str(),
            "translate" | "translation" | "tr"
        );
        let trimmed = text.trim();
        let resolved_text = if !trimmed.is_empty() {
            if !is_tr
                && let Some(CapturedContext::SelectedText { text: sel, .. }) =
                    self.captured_context.as_deref()
            {
                let sel_trimmed = sel.trim();
                if !sel_trimmed.is_empty()
                    && trimmed != sel_trimmed
                    && !trimmed.contains("\n\n---\n")
                {
                    format!("{trimmed}\n\n---\n{sel_trimmed}")
                } else {
                    text
                }
            } else {
                text
            }
        } else if let Some(ctx_text) = self
            .captured_context
            .as_ref()
            .and_then(|c| c.text_payload())
        {
            ctx_text.to_string()
        } else if self.last_foreground_hwnd != 0
            && self.settings.selection_enabled
            && !self.context_stripped_in_show
            && !self.cold_selection_retried_in_show
        {
            self.cold_selection_retried_in_show = true;
            return vec![HostEffect::RetryColdSelectionForAiPrompt {
                generation: self.show_generation,
                foreground_hwnd: self.last_foreground_hwnd,
                mode,
                text,
                target_lang,
            }];
        } else if !is_tr {
            self.dismiss_transient_state();
            return vec![
                HostEffect::HidePanel,
                HostEffect::OpenAgentWindow {
                    select_session_id: None,
                    initial_prompt: None,
                    draft_prompt: None,
                    attached_files: Vec::new(),
                },
            ];
        } else {
            return vec![toast_error(
                self.t("请先输入或选中文本", "Enter or select text first"),
            )];
        };

        let resolved_lang = target_lang
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                if is_tr {
                    resolve_translation_target_lang(
                        &self.query,
                        &resolved_text,
                        &self.settings.translation_target_lang,
                    )
                } else {
                    self.settings.translation_target_lang.clone()
                }
            });

        let Some(provider_cfg) = self.settings.active_ai_provider().cloned() else {
            self.ai_card_open = true;
            self.script_card_open = false;
            self.script_arg_prompt_open = false;
            return vec![
                HostEffect::SendToUi(HostToUi::AiStreamUpdate(TranslationStateView {
                    mode,
                    status: "error".to_string(),
                    source_text: resolved_text,
                    target_lang: resolved_lang,
                    output: String::new(),
                    error: Some(
                        self.t(
                            "尚未配置 AI 服务商，请前往「设置 -> AI 与模型」添加。",
                            "No AI provider configured. Open Settings -> AI to add one.",
                        )
                        .to_string(),
                    ),
                    provider_name: None,
                    model: None,
                    can_replace: false,
                    citations: Vec::new(),
                    rag_notice: None,
                })),
                HostEffect::ResizePanel,
            ];
        };

        let secret_key = ai_provider_secret_key(&provider_cfg.id);
        let has_api_key = self.secrets.has_secret(&secret_key);
        let api_key = self.secrets.get_secret(&secret_key).ok().flatten();
        let can_replace = self
            .captured_context
            .as_ref()
            .is_some_and(|c| c.can_replace_in_place());

        self.cancel_ai_prompt();
        let generation = self.ai_request_gen;
        let cancel = Arc::new(AtomicBool::new(false));
        self.ai_cancel = Arc::clone(&cancel);
        self.ai_card_open = true;
        self.script_card_open = false;
        self.script_arg_prompt_open = false;
        self.overlay = OverlayState::None;

        let provider_api_format = provider_cfg.resolved_api_format().to_string();
        let provider_view = TranslationProviderView {
            id: provider_cfg.id,
            name: provider_cfg.name,
            base_url: provider_cfg.base_url,
            model: provider_cfg.model,
            api_format: provider_api_format,
            has_api_key,
            active: true,
        };

        let (grounded_context, citations, rag_notice) = if !is_tr {
            let scope_dir = self.scope_stack.last().map(|s| PathBuf::from(&s.path));
            let selected_files: Vec<PathBuf> = match self.captured_context.as_deref() {
                Some(CapturedContext::SelectedFiles { paths, .. }) => {
                    paths.iter().map(PathBuf::from).collect()
                }
                _ => Vec::new(),
            };
            if scope_dir.is_some() || !selected_files.is_empty() {
                let conn = lumen::open_read(self.engine.db_path()).ok();
                let req = lumen::rag::RagRequest {
                    query: resolved_text.clone(),
                    scope_dir,
                    files: selected_files,
                    ..Default::default()
                };
                match lumen::rag::retrieve(conn.as_ref(), &req) {
                    Ok(ctx) if !ctx.citations.is_empty() => {
                        let count_str = ctx.citations.len().to_string();
                        let mut notice = crate::i18n::t_fmt(
                            &self.locale,
                            "rag.sources_header",
                            &[("count", count_str.as_str())],
                        );
                        if ctx.truncated {
                            notice.push_str(" · ");
                            notice.push_str(crate::i18n::t(&self.locale, "rag.excerpt_truncated"));
                        }
                        let views = ctx
                            .citations
                            .into_iter()
                            .map(|c| RagCitationView {
                                index: c.index,
                                path: c.path,
                                name: c.name,
                                pdf_page: c.pdf_page,
                                excerpt: c.excerpt,
                            })
                            .collect();
                        (Some(ctx.prompt_context), views, Some(notice))
                    }
                    Ok(ctx) => {
                        let empty_notice = if ctx.skipped_cloud > 0 {
                            crate::i18n::t_fmt(
                                &self.locale,
                                "rag.no_local_sources_cloud",
                                &[("count", &ctx.skipped_cloud.to_string())],
                            )
                        } else {
                            crate::i18n::t(&self.locale, "rag.no_local_sources").to_string()
                        };
                        (None, Vec::new(), Some(empty_notice))
                    }
                    Err(_) => (
                        None,
                        Vec::new(),
                        Some(crate::i18n::t(&self.locale, "rag.no_local_sources").to_string()),
                    ),
                }
            } else {
                (None, Vec::new(), None)
            }
        } else {
            (None, Vec::new(), None)
        };

        vec![
            HostEffect::StartAiPrompt {
                generation,
                mode,
                text: resolved_text,
                target_lang: resolved_lang,
                grounded_context,
                citations,
                rag_notice,
                provider: provider_view,
                api_key,
                can_replace,
                cancel,
            },
            HostEffect::ResizePanel,
        ]
    }

    pub(super) fn handle_apply_ai_result(&mut self, action: &str, text: String) -> Vec<HostEffect> {
        if text.is_empty() {
            return Vec::new();
        }
        match action.trim() {
            "replace" => {
                let target_hwnd = self.last_foreground_hwnd;
                self.mark_clipboard_consumed_or_stripped();
                self.dismiss_transient_state();
                vec![
                    HostEffect::ReplaceForegroundSelection { target_hwnd, text },
                    HostEffect::HideFloatingPreview,
                    HostEffect::HidePanel,
                ]
            }
            "copy" => {
                self.mark_clipboard_consumed_or_stripped();
                vec![HostEffect::CopyText {
                    text,
                    toast_message: Some(
                        self.t("已复制到剪贴板", "Copied to clipboard").to_string(),
                    ),
                }]
            }
            other => vec![toast_error(if self.is_zh() {
                format!("不支持的 AI 操作：{other}")
            } else {
                format!("Unsupported AI action: {other}")
            })],
        }
    }

    pub(super) fn handle_run_script(&mut self, id: &str) -> Vec<HostEffect> {
        let Some(entry) = self.scripts.entries().iter().find(|e| e.id == id).cloned() else {
            return vec![toast_error(self.t("未找到该脚本", "Script not found"))];
        };
        let argument = if let Some(placeholder) = entry.argument.clone() {
            match extract_script_argument(&self.query, &entry) {
                Some(arg) => Some(arg),
                None => {
                    self.script_arg_prompt_open = true;
                    return vec![
                        HostEffect::ResizePanel,
                        HostEffect::SendToUi(HostToUi::ScriptArgumentPrompt {
                            script_id: entry.id,
                            title: entry.title,
                            alias: entry.alias,
                            placeholder,
                        }),
                    ];
                }
            }
        } else {
            None
        };
        self.dispatch_script_execution(entry, argument)
    }

    pub(super) fn handle_submit_script_argument(
        &mut self,
        id: &str,
        argument: String,
    ) -> Vec<HostEffect> {
        self.script_arg_prompt_open = false;
        let Some(entry) = self.scripts.entries().iter().find(|e| e.id == id).cloned() else {
            return vec![toast_error(self.t("未找到该脚本", "Script not found"))];
        };
        let resolved_arg = (!argument.trim().is_empty()).then_some(argument);
        self.dispatch_script_execution(entry, resolved_arg)
    }

    pub(super) fn dispatch_script_execution(
        &mut self,
        entry: ScriptEntry,
        argument: Option<String>,
    ) -> Vec<HostEffect> {
        let selected_paths = self
            .captured_context
            .as_ref()
            .map(|c| c.file_paths().to_vec())
            .unwrap_or_default();
        self.script_arg_prompt_open = false;
        self.script_card_open = matches!(entry.mode, ScriptMode::FullOutput | ScriptMode::Inline);
        self.ai_card_open = false;
        self.overlay = OverlayState::None;
        let mut effects = vec![HostEffect::RunScript {
            entry,
            argument,
            selected_paths,
        }];
        if self.script_card_open {
            effects.push(HostEffect::ResizePanel);
        }
        effects
    }

    pub(super) fn rescan_scripts(&mut self) {
        if !self.settings.scripts_enabled {
            self.scripts = ScriptCatalog::default();
            return;
        }
        let is_default_dir = self.settings_path == WinSettings::default_path();
        if is_default_dir || self.settings.scripts_folder.is_some() {
            self.scripts = ScriptCatalog::scan(self.settings.scripts_folder.as_deref());
        } else {
            self.scripts = ScriptCatalog::default();
        }
    }

    /// Processes Gemma download progress ticks pushed from the WinHTTP background thread.
    pub fn handle_gemma_download_progress(
        &mut self,
        pct: Option<u8>,
        message: String,
    ) -> Vec<HostEffect> {
        if !self.gemma_downloading {
            return Vec::new();
        }
        self.gemma_progress_pct = pct;
        self.gemma_status_msg = Some(message);
        let mut effects = Vec::new();
        self.push_settings_snapshot_into(&mut effects);
        effects
    }

    /// Processes Gemma asset download completion/cancellation/error on the host state machine.
    pub fn handle_gemma_download_finished(
        &mut self,
        result: Result<(), String>,
        cancelled: bool,
    ) -> Vec<HostEffect> {
        self.gemma_downloading = false;
        self.gemma_progress_pct = None;
        self.refresh_gemma_cache();
        let mut effects = Vec::new();
        match result {
            Ok(()) => {
                // Auto-enable and kick off initial local semantic/image indexing right after
                // verified download so one-click setup requires zero follow-up configuration.
                let was_enabled = self.settings.gemma_semantic_enabled;
                self.settings_mut().gemma_semantic_enabled = true;
                self.sync_engine_embedding_config();
                if !was_enabled {
                    effects.extend(self.persist_settings());
                }
                self.gemma_status_msg = Some(
                    self.t(
                        "模型下载与校验完成，已自动启用并开始建立索引…",
                        "Models verified and enabled automatically. Starting indexing...",
                    )
                    .to_string(),
                );
                effects.push(toast_info(self.t(
                    "EmbeddingGemma 2 已自动配置并启用",
                    "EmbeddingGemma 2 configured and enabled automatically",
                )));
                if !self.gemma_indexing {
                    self.gemma_indexing = true;
                    effects.push(HostEffect::TriggerGemmaIndex);
                }
                if let Some(backfill) = self.build_schedule_clipboard_backfill_effect() {
                    effects.push(backfill);
                }
            }
            Err(_) if cancelled => {
                self.gemma_status_msg =
                    Some(self.t("下载已取消", "Download cancelled").to_string());
                effects.push(toast_info(self.t(
                    "已取消 EmbeddingGemma 2 下载",
                    "Cancelled EmbeddingGemma 2 download",
                )));
            }
            Err(err) => {
                self.record_diagnostic("ERROR", "gemma-assets", format!("download failed: {err}"));
                self.gemma_status_msg = Some(if self.is_zh() {
                    format!("下载失败：{err}")
                } else {
                    format!("Download failed: {err}")
                });
                effects.push(toast_error(if self.is_zh() {
                    format!("EmbeddingGemma 2 下载失败：{err}")
                } else {
                    format!("EmbeddingGemma 2 download failed: {err}")
                }));
            }
        }
        self.push_settings_snapshot_into(&mut effects);
        effects
    }

    /// Processes background Gemma asset uninstall completion on the host state machine.
    pub fn handle_gemma_assets_deleted(
        &mut self,
        _target: GemmaUninstallTarget,
        result: Result<GemmaUninstallReport, String>,
    ) -> Vec<HostEffect> {
        self.gemma_uninstalling = false;
        self.refresh_gemma_cache();
        let mut effects = Vec::new();
        match result {
            Ok(report) => {
                let has_model = self.cached_gemma_home.as_ref().is_some_and(|h| h.has_model);
                if !has_model
                    && crate::settings::normalize_embedding_backend(
                        &self.settings.embedding_backend,
                    ) != "local_openai"
                    && self.settings.gemma_semantic_enabled
                {
                    self.settings_mut().gemma_semantic_enabled = false;
                    self.sync_engine_embedding_config();
                    effects.extend(self.persist_settings());
                }
                let size_label = format_gemma_bytes(report.reclaimed_bytes);
                let msg = crate::i18n::t_fmt(
                    self.locale(),
                    "gemma.uninstall_success",
                    &[("size", &size_label)],
                );
                self.gemma_status_msg = Some(msg.clone());
                self.push_settings_snapshot_into(&mut effects);
                effects.push(HostEffect::RefreshSettingsProbes);
                effects.push(toast_info(msg));
            }
            Err(err) => {
                self.record_diagnostic("ERROR", "gemma-assets", format!("uninstall failed: {err}"));
                let msg =
                    crate::i18n::t_fmt(self.locale(), "gemma.uninstall_failed", &[("error", &err)]);
                self.gemma_status_msg = Some(msg.clone());
                self.push_settings_snapshot_into(&mut effects);
                effects.push(HostEffect::RefreshSettingsProbes);
                effects.push(toast_error(msg));
            }
        }
        effects
    }

    /// Processes background Gemma semantic/image batch indexing completion.
    pub fn handle_gemma_index_finished(
        &mut self,
        result: Result<(usize, usize), String>,
    ) -> Vec<HostEffect> {
        self.gemma_indexing = false;
        self.refresh_gemma_cache();
        let mut effects = Vec::new();
        match result {
            Ok((chunks, images)) => {
                self.gemma_status_msg = Some(if self.is_zh() {
                    format!("已索引 {chunks} 个语义切片与 {images} 张图片")
                } else {
                    format!("Indexed {chunks} semantic chunks and {images} images")
                });
                self.push_settings_snapshot_into(&mut effects);
                effects.push(toast_info(if self.is_zh() {
                    format!("Gemma 索引完成（{chunks} 个切片，{images} 张图片）")
                } else {
                    format!("Gemma index complete ({chunks} chunks, {images} images)")
                }));
            }
            Err(err) => {
                self.record_diagnostic("ERROR", "gemma", format!("indexing failed: {err}"));
                self.gemma_status_msg = Some(err.clone());
                self.push_settings_snapshot_into(&mut effects);
                effects.push(toast_error(if self.is_zh() {
                    format!("Gemma 索引失败：{err}")
                } else {
                    format!("Gemma indexing failed: {err}")
                }));
            }
        }
        effects
    }

    /// Processes background Local OpenAI embedding endpoint test completion.
    pub fn handle_local_openai_embedding_tested(
        &mut self,
        result: std::result::Result<usize, String>,
    ) -> Vec<HostEffect> {
        let mut effects = Vec::new();
        match result {
            Ok(dims) => {
                let summary = if self.is_zh() {
                    format!("连接成功（向量维度：{dims}）")
                } else {
                    format!("Connected ({dims} dims)")
                };
                self.local_openai_test_result = Some(summary.clone());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(summary));
            }
            Err(err) => {
                let summary = if self.is_zh() {
                    format!("连接失败：{err}")
                } else {
                    format!("Connection failed: {err}")
                };
                self.local_openai_test_result = Some(summary.clone());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_error(summary));
            }
        }
        effects
    }

    /// Prompts for an offline Gemma asset via `picker` and transitions into background import.
    pub fn pick_and_import_offline_gemma_with(
        &mut self,
        picker: &dyn OfflineGemmaDialogAdapter,
    ) -> Vec<HostEffect> {
        let Some(path) = picker.pick_offline_gemma_file() else {
            return Vec::new();
        };
        self.begin_offline_gemma_import(path)
    }

    /// Transitions state for a selected offline Gemma asset path and emits the background import effect.
    pub fn begin_offline_gemma_import(&mut self, src_path: PathBuf) -> Vec<HostEffect> {
        self.gemma_status_msg = Some(
            self.t(
                "正在校验并导入本地 Gemma 文件…",
                "Verifying and importing local Gemma asset...",
            )
            .to_string(),
        );
        vec![
            self.settings_snapshot_effect(),
            HostEffect::ImportOfflineGemmaFile {
                src_path,
                gemma_home: self.gemma_home_dir(),
            },
        ]
    }

    /// Processes background offline Gemma asset import completion on the host state machine.
    pub fn handle_offline_gemma_imported(
        &mut self,
        result: std::result::Result<OfflineGemmaImportKind, String>,
    ) -> Vec<HostEffect> {
        self.refresh_gemma_cache();
        let mut effects = Vec::new();
        match result {
            Ok(kind) => {
                let kind_label = match kind {
                    OfflineGemmaImportKind::Model => {
                        self.t("EmbeddingGemma 2 文本模型", "EmbeddingGemma 2 text model")
                    }
                    OfflineGemmaImportKind::Projector => self.t(
                        "EmbeddingGemma 2 图像投影模型",
                        "EmbeddingGemma 2 image projector",
                    ),
                    OfflineGemmaImportKind::RuntimeArchive => {
                        self.t("llama.cpp 运行时组件", "llama.cpp runtime")
                    }
                };
                let msg = if self.is_zh() {
                    format!("已校验并导入 {kind_label}")
                } else {
                    format!("Verified and imported {kind_label}")
                };
                self.gemma_status_msg = Some(msg.clone());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_info(msg));
                if let Some(backfill) = self.build_schedule_clipboard_backfill_effect() {
                    effects.push(backfill);
                }
            }
            Err(err) => {
                self.record_diagnostic(
                    "ERROR",
                    "gemma-assets",
                    format!("offline import failed: {err}"),
                );
                let msg = if self.is_zh() {
                    format!("导入本地 Gemma 文件失败：{err}")
                } else {
                    format!("Offline Gemma import failed: {err}")
                };
                self.gemma_status_msg = Some(msg.clone());
                effects.push(self.settings_snapshot_effect());
                effects.push(toast_error(msg));
            }
        }
        effects
    }

    /// Processes background update feed check results.
    pub fn handle_update_check_completed(
        &mut self,
        outcome: UpdateCheckOutcome,
    ) -> Vec<HostEffect> {
        self.handle_update_check_completed_with_mode(outcome, false)
    }

    /// Processes background update feed check results; when `silent` is `true` (startup auto-check),
    /// only new-version availability emits a toast while up-to-date and transient errors stay silent.
    pub fn handle_update_check_completed_with_mode(
        &mut self,
        outcome: UpdateCheckOutcome,
        silent: bool,
    ) -> Vec<HostEffect> {
        let is_zh = self.is_zh();
        let msg = localized_update_status_message(&outcome, is_zh);
        match outcome {
            UpdateCheckOutcome::Available(manifest) => {
                self.last_update_check_at = Some(current_unix_ms());
                let ver = manifest.version.clone();
                let is_portable = crate::paths::is_portable();
                match crate::updater::resolve_update_artifact(&manifest, is_portable) {
                    Ok((kind, url, sha256, _size)) => {
                        self.update_manifest = Some(manifest.clone());
                        self.update_status = UpdateStatusView {
                            state: "available".to_string(),
                            latest_version: Some(ver),
                            notes: (!manifest.notes.trim().is_empty()).then_some(manifest.notes),
                            download_url: Some(url),
                            expected_sha256: Some(sha256),
                            installer_path: None,
                            sha256_verified: false,
                            error: None,
                            artifact_kind: Some(kind.as_str().to_string()),
                        };
                        let mut effects = vec![toast_info(msg)];
                        self.push_settings_snapshot_into(&mut effects);
                        effects
                    }
                    Err(err) => {
                        let localized_err = localize_updater_error(&err.to_string(), is_zh);
                        self.update_manifest = None;
                        self.update_status = UpdateStatusView {
                            state: "error".to_string(),
                            latest_version: Some(ver),
                            notes: (!manifest.notes.trim().is_empty()).then_some(manifest.notes),
                            download_url: None,
                            expected_sha256: None,
                            installer_path: None,
                            sha256_verified: false,
                            error: Some(localized_err.clone()),
                            artifact_kind: Some("portable_zip".to_string()),
                        };
                        let mut effects = vec![toast_error(localized_err)];
                        self.push_settings_snapshot_into(&mut effects);
                        effects
                    }
                }
            }
            UpdateCheckOutcome::UpToDate { latest, .. } => {
                self.last_update_check_at = Some(current_unix_ms());
                self.update_manifest = None;
                self.update_status = UpdateStatusView {
                    state: "up_to_date".to_string(),
                    latest_version: Some(latest),
                    ..UpdateStatusView::default()
                };
                let mut effects = Vec::new();
                self.push_settings_snapshot_into(&mut effects);
                if !silent {
                    effects.push(toast_info(msg));
                }
                effects
            }
            UpdateCheckOutcome::Error(err) => {
                self.record_diagnostic(
                    "ERROR",
                    "updater",
                    format!("check failed (silent={silent}): {err}"),
                );
                if silent {
                    return Vec::new();
                }
                self.last_update_check_at = Some(current_unix_ms());
                let localized_err = localize_updater_error(&err, is_zh);
                self.update_status = UpdateStatusView {
                    state: "error".to_string(),
                    error: Some(localized_err),
                    ..UpdateStatusView::default()
                };
                let mut effects = vec![toast_error(msg)];
                self.push_settings_snapshot_into(&mut effects);
                effects
            }
        }
    }

    /// Processes verified installer download completion.
    pub fn handle_update_download_completed(
        &mut self,
        result: Result<PathBuf, String>,
    ) -> Vec<HostEffect> {
        let is_zh = self.is_zh();
        match result {
            Ok(path) => {
                self.update_status.state = "downloaded".to_string();
                self.update_status.sha256_verified = true;
                self.update_status.installer_path = Some(path.to_string_lossy().into_owned());
                self.update_status.error = None;
                vec![
                    self.settings_snapshot_effect(),
                    toast_info(self.t(
                        "已下载并校验更新安装包，可立即安装",
                        "Verified update installer is ready to install",
                    )),
                ]
            }
            Err(err) => {
                self.record_diagnostic("ERROR", "updater", format!("download failed: {err}"));
                let localized_err = localize_updater_error(&err, is_zh);
                self.update_status.state = "error".to_string();
                self.update_status.sha256_verified = false;
                self.update_status.installer_path = None;
                self.update_status.error = Some(localized_err.clone());
                vec![
                    self.settings_snapshot_effect(),
                    toast_error(if is_zh {
                        format!("下载更新失败：{localized_err}")
                    } else {
                        format!("Update download failed: {localized_err}")
                    }),
                ]
            }
        }
    }

    /// Builds a debounced asynchronous enriched clipboard search effect when the active clipboard
    /// query is eligible under [`lumen_domain::clipboard_search::query_eligible_for_enriched_search`]
    /// (including single-CJK queries such as `"img 人"` or `"人"`).
    pub(super) fn build_schedule_clipboard_enriched_search_effect(&self) -> Option<HostEffect> {
        if !self.settings.clipboard_enabled || !self.is_clipboard_panel_mode() {
            return None;
        }
        let tail = self.clipboard_query_tail()?;
        let now_ms = current_unix_ms();
        let tz_offset_secs = crate::clipboard::local_tz_offset_secs();
        let effective = lumen_domain::clipboard_search::parse_clipboard_query_at_with_sort(
            tail,
            self.clipboard_filter,
            self.clipboard_sort,
            Some(now_ms),
            tz_offset_secs,
        );
        let (allow_file_body, allow_text_semantic, allow_image_semantic, _) =
            self.clipboard_capabilities();
        if !lumen_domain::clipboard_search::query_eligible_for_enriched_search(
            &effective,
            allow_file_body,
            allow_text_semantic,
            allow_image_semantic,
        ) {
            return None;
        }
        let live_clips = self
            .clipboard
            .items
            .iter()
            .map(crate::clipboard::ClipboardHistoryItem::to_live_clip_ref)
            .collect();
        Some(HostEffect::ScheduleClipboardEnrichedSearch {
            generation: self.clipboard_enriched_query_gen,
            vectors_db: self.clipboard_vectors_db_path(),
            request: lumen::clipboard_index::ClipboardEnrichedRequest {
                query: tail.to_string(),
                ui_filter: self.clipboard_filter,
                live_clips,
                allow_file_body,
                allow_text_semantic,
                allow_image_semantic,
                limit: self.settings.clipboard_limit.clamp(1, 200),
                now_ms: Some(now_ms),
                tz_offset_secs,
            },
        })
    }

    /// Inspects existing clipboard history (newest-first) against `clipboard-vectors.sqlite`
    /// (pure read-only, `<1ms`, zero model spawn) and builds an incremental background backfill
    /// plan for un-OCR'd images, missing text vectors, and missing image vectors.
    pub fn build_schedule_clipboard_backfill_effect(&mut self) -> Option<HostEffect> {
        if !self.settings.clipboard_enabled
            || self.clipboard.items.is_empty()
            || self.clipboard_backfill_in_flight
        {
            return None;
        }
        let (_, allow_text_semantic, allow_image_semantic, auto_background_ocr) =
            self.clipboard_capabilities();
        if !allow_text_semantic && !allow_image_semantic && !auto_background_ocr {
            return None;
        }

        let mut ocr_items = Vec::new();
        let mut text_candidates = Vec::new();
        let mut text_inputs: std::collections::HashMap<
            String,
            lumen::clipboard_index::ClipboardTextInput,
        > = std::collections::HashMap::new();
        let mut image_candidates = Vec::new();
        let mut image_inputs: std::collections::HashMap<
            String,
            lumen::clipboard_index::ClipboardImageInput,
        > = std::collections::HashMap::new();

        for item in &self.clipboard.items {
            if item.is_sensitive_for_indexing() {
                continue;
            }
            if auto_background_ocr
                && item.kind == "image"
                && item.ocr_text.is_none()
                && !self.clipboard_ocr_attempted_ids.contains(&item.id)
                && let Some(image_path) = item.resolve_ocr_image_path()
            {
                ocr_items.push(ClipboardBackfillOcrItem {
                    id: item.id.clone(),
                    image_path,
                });
            }
            if allow_text_semantic
                && matches!(item.kind.as_str(), "text" | "image")
                && let Some((_, trimmed_text)) = item.text_embed_digest()
                && !lumen_domain::clipboard_policy::is_sensitive_expiring_text(&trimmed_text)
            {
                let digest = item.vector_digest();
                text_candidates.push(lumen::clipboard_index::ClipboardVectorCandidate {
                    id: item.id.clone(),
                    digest: digest.clone(),
                });
                text_inputs.insert(
                    item.id.clone(),
                    lumen::clipboard_index::ClipboardTextInput {
                        id: item.id.clone(),
                        digest,
                        text: trimmed_text,
                        sensitive: false,
                    },
                );
            }
            if allow_image_semantic
                && item.kind == "image"
                && let Some(path) = item.file_path.as_deref().filter(|p| !p.trim().is_empty())
            {
                let digest = item.vector_digest();
                image_candidates.push(lumen::clipboard_index::ClipboardVectorCandidate {
                    id: item.id.clone(),
                    digest: digest.clone(),
                });
                image_inputs.insert(
                    item.id.clone(),
                    lumen::clipboard_index::ClipboardImageInput {
                        id: item.id.clone(),
                        digest,
                        png_bytes: Vec::new(),
                        image_path: Some(PathBuf::from(path)),
                    },
                );
            }
        }

        let vectors_db = self.clipboard_vectors_db_path();
        let (text_items, image_items) = if text_candidates.is_empty() && image_candidates.is_empty()
        {
            (Vec::new(), Vec::new())
        } else {
            let status = self
                .engine
                .clipboard_vector_status(
                    &vectors_db,
                    &text_candidates,
                    &image_candidates,
                    allow_image_semantic,
                )
                .ok()?;
            let missing_texts: Vec<lumen::clipboard_index::ClipboardTextInput> = status
                .missing_text_ids
                .into_iter()
                .filter_map(|id| text_inputs.remove(&id))
                .collect();
            let missing_images: Vec<lumen::clipboard_index::ClipboardImageInput> = status
                .missing_image_ids
                .into_iter()
                .filter_map(|id| image_inputs.remove(&id))
                .collect();
            (missing_texts, missing_images)
        };

        for ocr in &ocr_items {
            self.clipboard_ocr_attempted_ids.insert(ocr.id.clone());
        }

        if ocr_items.is_empty() && text_items.is_empty() && image_items.is_empty() {
            return None;
        }

        let vector_total = text_items.len() + image_items.len();
        let cancel = if vector_total > 0 {
            let fresh = Arc::new(AtomicBool::new(false));
            self.clipboard_backfill_cancel = Arc::clone(&fresh);
            self.clipboard_backfill_in_flight = true;
            self.clipboard_deleted_during_backfill = false;
            self.clipboard_backfill_progress = Some(ClipboardBackfillProgress {
                indexed: 0,
                total: vector_total,
                done: false,
            });
            fresh
        } else {
            Arc::clone(&self.clipboard_backfill_cancel)
        };

        Some(HostEffect::ScheduleClipboardBackfill(
            ClipboardBackfillPlan {
                vectors_db,
                ocr_items,
                text_items,
                image_items,
                cancel,
            },
        ))
    }

    /// Applies incremental progress from the background clipboard backfill worker, updating
    /// `clipboard_indexing_status`, clearing it on completion, and re-scheduling active
    /// enriched clipboard search whenever newly indexed clips land.
    pub fn handle_clipboard_backfill_progress(
        &mut self,
        progress: ClipboardBackfillProgress,
    ) -> Vec<HostEffect> {
        let finished = progress.done || progress.total == 0 || progress.indexed >= progress.total;
        if finished {
            self.clipboard_backfill_in_flight = false;
            self.clipboard_backfill_progress = None;
            if self.clipboard_deleted_during_backfill {
                self.clipboard_deleted_during_backfill = false;
                self.prune_clipboard_vectors_to_live();
            }
        } else {
            self.clipboard_backfill_in_flight = true;
            self.clipboard_backfill_progress = Some(progress);
        }

        if !self.is_clipboard_panel_mode() {
            return Vec::new();
        }
        let mut effects = vec![self.results_update_effect()];
        if progress.indexed > 0 {
            self.clipboard_enriched_query_gen =
                self.clipboard_enriched_query_gen.wrapping_add(1).max(1);
            if let Some(enriched) = self.build_schedule_clipboard_enriched_search_effect() {
                effects.push(enriched);
            }
        }
        effects
    }

    /// Applies asynchronous enriched clipboard search hits for `generation`, dropping stale replies
    /// while preserving the currently selected clip if still present after fusion.
    pub fn handle_clipboard_enriched_search_completed(
        &mut self,
        generation: u64,
        hits: Vec<lumen_domain::clipboard_search::ClipboardSearchHit>,
    ) -> Vec<HostEffect> {
        if generation != self.clipboard_enriched_query_gen || !self.is_clipboard_panel_mode() {
            return Vec::new();
        }
        let prev_selected_id = self.results.get(self.selected_index).map(|r| r.id.clone());
        self.clipboard_enriched_hits = hits;
        self.refresh_results_with_options(true, true);
        if self.selected_index > 0
            && let Some(prev_id) = prev_selected_id
            && let Some(relocated) = self.results.iter().position(|r| r.id == prev_id)
        {
            self.selected_index = relocated;
        }
        vec![self.results_update_effect(), HostEffect::ResizePanel]
    }

    /// Resolves `HostEffect`s when an offline clipboard OCR task finishes (either user-initiated
    /// manual OCR with `silent == false`, or auto-background OCR with `silent == true`).
    pub fn handle_clipboard_ocr_completed(
        &mut self,
        clip_id: &str,
        result: Result<String, String>,
        silent: bool,
    ) -> Vec<HostEffect> {
        self.clipboard_ocr_attempted_ids.insert(clip_id.to_string());
        let locale = self.locale().to_string();
        match result {
            Ok(raw_text) => {
                let trimmed = raw_text.trim();
                if trimmed.is_empty() {
                    if silent {
                        return Vec::new();
                    }
                    return vec![toast_info(
                        crate::i18n::t(&locale, "clipboard.ocr.empty").to_string(),
                    )];
                }
                let persisted = self
                    .clipboard
                    .set_ocr_text_in_memory(clip_id, Some(trimmed.to_string()));
                if persisted {
                    let _ = self.save_clipboard_and_flush();
                }

                let mut effects = Vec::new();
                if !silent {
                    effects.push(HostEffect::CopyText {
                        text: trimmed.to_string(),
                        toast_message: Some(
                            crate::i18n::t(&locale, "clipboard.ocr.success").to_string(),
                        ),
                    });
                }

                if self.is_clipboard_panel_mode() {
                    self.refresh_results_with_options(true, true);
                    effects.push(self.results_update_effect());
                    effects.push(HostEffect::ResizePanel);
                }

                // Enqueue background text vectorization for OCR text, strictly skipping secrets/OTPs;
                // if OCR reveals sensitive text on an image that already had an image vector, purge it.
                if !lumen_domain::clipboard_policy::is_sensitive_expiring_text(trimmed) {
                    let (_, allow_text_semantic, _, _) = self.clipboard_capabilities();
                    if allow_text_semantic
                        && let Some(item) = self.clipboard.get_item(clip_id)
                        && !item.is_sensitive_for_indexing()
                    {
                        effects.push(HostEffect::IndexClipboardTexts {
                            vectors_db: self.clipboard_vectors_db_path(),
                            items: vec![lumen::clipboard_index::ClipboardTextInput {
                                id: item.id.clone(),
                                digest: item.vector_digest(),
                                text: trimmed.to_string(),
                                sensitive: false,
                            }],
                        });
                    }
                } else {
                    self.note_clipboard_vectors_mutated();
                    self.delete_clipboard_vectors_for_ids(&[clip_id.to_string()]);
                }
                effects
            }
            Err(_) => {
                if silent {
                    Vec::new()
                } else {
                    vec![toast_error(
                        crate::i18n::t(&locale, "clipboard.ocr.failed").to_string(),
                    )]
                }
            }
        }
    }
}

/// Reads at most the trailing `max_bytes` of a local non-symlink/non-reparse file without
/// triggering cloud-placeholder hydration.
fn format_gemma_bytes(bytes: u64) -> String {
    const KB: f64 = 1000.0;
    const MB: f64 = 1000.0 * 1000.0;
    const GB: f64 = 1000.0 * 1000.0 * 1000.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.0} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn read_safe_tail(path: &Path, max_bytes: usize) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};

    if max_bytes == 0 || !crate::paths::is_regular_non_reparse_file(path) {
        return None;
    }
    let mut file = fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len == 0 {
        return None;
    }
    let to_read = (len as usize).min(max_bytes);
    let offset = len.saturating_sub(to_read as u64);
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut buf = Vec::with_capacity(to_read);
    file.take(to_read as u64).read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf).trim().to_string();
    (!text.is_empty()).then_some(text)
}
