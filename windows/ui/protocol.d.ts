/**
 * Lumen Windows WebView2 <-> Rust Host IPC Protocol Contract.
 *
 * Kept in lockstep with `windows/src/protocol.rs` (`UiToHost` & `HostToUi`).
 * Automated drift detection runs in `protocol::tests::protocol_dts_covers_all_ui_to_host_and_host_to_ui_variants`.
 */

export type DefaultFileAction = "open" | "reveal";
export type UpdateChannel = "stable" | "prerelease";
export type SearchSort = "relevance" | "time_desc" | "time_asc" | "size_desc" | "size_asc";

export interface ScopeBreadcrumb {
  path: string;
  name: string;
}

export interface IndexScopeView {
  documents?: boolean;
  roots?: string[];
  allow?: string[];
  deny?: string[];
  content_roots?: string[];
  enable_pdf?: boolean;
  enable_docx?: boolean;
  enable_text?: boolean;
  enable_images?: boolean;
  enable_code?: boolean;
  extra_allow_ext?: string[];
  extra_deny_ext?: string[];
  extra_deny_folders?: string[];
  filename_deny_extensions?: string[];
  filename_deny_folders?: string[];
  image_ocr_enabled?: boolean;
  ocr_languages?: string[];
}

export interface ResultRow {
  id: string;
  title: string;
  subtitle: string;
  path: string;
  kind: string;
  availability: string;
  category_badge: string | null;
  icon_data_uri: string | null;
  symbol: string | null;
  snippet: string | null;
  has_preview: boolean;
  highlight_ranges: Array<[number, number]>;
  mtime?: number | null;
  size_bytes?: number | null;
}

export type OverlayState =
  | { type: "none" }
  | { type: "context_menu"; items: ContextActionItem[] }
  | { type: "inline_preview"; state: PreviewUiState };

export interface ContextActionItem {
  id: string;
  title: string;
  subtitle?: string | null;
  shortcut?: string | null;
  destructive?: boolean;
}

export type PreviewUiState =
  | { type: "hidden" }
  | { type: "loading"; path: string; title: string }
  | {
      type: "ready";
      path: string;
      title: string;
      format: string;
      token: string;
      url: string;
      csp_nonce: string;
      viewport_height: number;
      match_count: number;
      sheet_names: string[];
      active_sheet: number;
      total_pages: number;
      current_page: number;
    }
  | { type: "placeholder"; path: string; name: string; provider: string }
  | { type: "downloading"; path: string; name: string; provider: string; progress_pct: number | null }
  | { type: "unavailable"; path: string; title: string; reason: string };

export interface FileDialogBanner {
  app_name: string;
  kind: string;
  hwnd: number;
}

export interface QuickSwitchFolder {
  path: string;
  name: string;
  pinned: boolean;
}

export interface HotKeyStatusView {
  active: boolean;
  shortcut: string;
  conflict: string | null;
}

export interface IndexStatusView {
  file_indexing_enabled?: boolean;
  ready: boolean;
  indexing: boolean;
  total_items: number;
  message: string | null;
  indexing_paused?: boolean;
  battery_paused?: boolean;
  allow_heavy_on_battery?: boolean;
  content_coverage?: Record<string, unknown> | null;
  semantic_coverage?: Record<string, unknown> | null;
  image_coverage?: Record<string, unknown> | null;
}

export interface CapturedContextView {
  kind: string;
  app_name?: string | null;
  text?: string | null;
  preview?: string | null;
  paths?: string[];
  char_count?: number;
}

export interface SnippetItemView {
  id: string;
  title: string;
  alias: string;
  content: string;
  pinned_to_home: boolean;
}

export interface ClipboardItemView {
  id: string;
  kind: string;
  preview: string;
  text?: string | null;
  file_path?: string | null;
  paths?: string[];
  image_data_uri?: string | null;
  pinned: boolean;
  source_app?: string | null;
  created_at_ms?: number;
  expires_at_ms?: number | null;
}

export interface TranslationProviderView {
  id: string;
  name: string;
  base_url: string;
  model: string;
  api_format?: string | null;
  active: boolean;
  has_api_key: boolean;
}

export interface TranslationStateView {
  mode: string;
  status: string;
  source_text?: string | null;
  output?: string | null;
  error?: string | null;
  provider_name?: string | null;
  target_lang?: string | null;
  can_replace?: boolean;
  citations?: Array<Record<string, unknown>>;
}

export interface ScriptOutputView {
  title: string;
  exit_code: number;
  stdout: string;
  stderr: string;
  truncated: boolean;
}

export interface AgentIndexedFileHit {
  path: string;
  name: string;
  parent: string;
  kind: string;
}

export interface AgentRejectedFile {
  path: string;
  name: string;
  reason: string;
}

export interface SettingsSnapshot {
  [key: string]: unknown;
}

/** Messages sent from WebView2 UI -> Native Rust host (`UiToHost`). */
export type UiToHost =
  | { type: "ready" }
  | {
      type: "wake_metric";
      wake_id: number;
      input_ready_us?: number | null;
      first_results_us?: number | null;
      first_frame_proxy_us?: number | null;
      result_count?: number;
    }
  | { type: "query_changed"; query: string; scope_stack?: ScopeBreadcrumb[]; mode?: string | null; query_gen?: number }
  | { type: "move_selection"; delta: number }
  | { type: "activate"; index: number; alternate?: boolean; expected_id?: string | null; results_gen?: number | null }
  | { type: "toggle_context_menu" }
  | { type: "run_context_action"; action_id: string; path: string }
  | { type: "run_quick_action"; action_id: string }
  | { type: "push_folder_scope"; path: string; name: string }
  | { type: "pop_folder_scope" }
  | { type: "toggle_inline_preview" }
  | { type: "close_inline_preview" }
  | { type: "open_floating_preview" }
  | { type: "close_floating_preview" }
  | { type: "navigate_floating_preview"; delta: number }
  | { type: "close_panel" }
  | { type: "dismiss_card" }
  | { type: "quick_switch_select"; path: string; is_dir: boolean }
  | { type: "quick_switch_dismiss" }
  | { type: "set_default_file_action"; action: DefaultFileAction }
  | { type: "set_folder_alias"; alias: string; path: string }
  | { type: "remove_folder_alias"; alias: string }
  | { type: "set_hotkey"; modifiers?: number; vk?: number; double_tap?: string | null }
  | { type: "set_clipboard_hotkey"; shortcut?: string | null }
  | { type: "set_tiling_hotkey"; action: string; shortcut?: string | null }
  | { type: "set_hotkey_recording"; active: boolean }
  | { type: "set_panel_keybinding_recording"; active: boolean }
  | { type: "set_keybinding"; action_id: string; chord?: string | null; conflict_mode?: "reject" | "replace" | "swap" | null }
  | { type: "reset_keybinding"; action_id: string }
  | { type: "reset_all_keybindings" }
  | { type: "dismiss_keybinding_conflict" }
  | { type: "ime_composition"; active: boolean }
  | { type: "preview_sheet_select"; index: number }
  | { type: "preview_pdf_page"; page: number }
  | { type: "open_citation_preview"; path: string; query?: string; pdf_page?: number | null }
  | { type: "hydrate_and_preview"; path: string; floating?: boolean }
  | { type: "cancel_preview_hydration" }
  | { type: "open_settings"; tab?: string | null }
  | { type: "request_settings_snapshot" }
  | { type: "strip_captured_context" }
  | { type: "set_theme_mode"; mode: string }
  | { type: "set_locale"; locale?: string | null }
  | { type: "set_show_recent_files"; enabled: boolean }
  | { type: "import_migration"; path?: string | null }
  | { type: "export_config_bundle"; path?: string | null }
  | { type: "export_diagnostics_report"; path?: string | null }
  | { type: "set_launch_at_login"; enabled: boolean }
  | { type: "set_clipboard_config"; enabled: boolean; limit: number }
  | { type: "set_clipboard_feedback"; sound: boolean; hud: boolean }
  | { type: "set_clipboard_ignored_apps"; apps: string[] }
  | { type: "set_clipboard_sensitive_ttl"; ttl_secs: number }
  | { type: "resolve_clipboard_migration"; keep_enabled: boolean; clear_history?: boolean }
  | { type: "clipboard_action"; action: string; id?: string | null }
  | { type: "clipboard_edit_text"; id: string; text: string }
  | { type: "clipboard_merge"; ids: string[]; separator: string; copy_after?: boolean }
  | { type: "set_clip_delete_confirmation"; enabled: boolean }
  | { type: "count_clips"; request_id: number; before_ms: number; kind: string }
  | { type: "clean_clips"; before_ms: number; kind: string }
  | { type: "paste_clips"; ids: string[]; results_gen: number; reopen?: boolean }
  | { type: "clipboard_delete_many"; ids: string[] }
  | { type: "set_clipboard_filter"; filter: string }
  | { type: "set_file_sort"; sort: SearchSort }
  | { type: "set_file_sort_menu_open"; open: boolean }
  | { type: "set_clipboard_sort"; sort: SearchSort }
  | { type: "set_selection_enabled"; enabled: boolean }
  | { type: "set_bookmarks_enabled"; enabled: boolean }
  | { type: "set_browser_tabs_blend_enabled"; enabled: boolean }
  | { type: "set_currency_auto_refresh"; enabled: boolean }
  | { type: "refresh_currency_rates" }
  | { type: "save_snippet"; id?: string | null; title: string; alias: string; content: string; pinned_to_home?: boolean }
  | { type: "delete_snippet"; id: string }
  | { type: "toggle_snippet_pin"; id: string }
  | { type: "pick_folder_for"; target: string }
  | { type: "pick_file_for_diagnosis" }
  | { type: "apply_index_scope"; scope: IndexScopeView }
  | { type: "trigger_reindex" }
  | { type: "volume_action"; action: string; path: string }
  | { type: "remove_quick_switch_pin"; path: string }
  | { type: "add_quick_switch_pin"; path: string; name?: string | null }
  | {
      type: "save_ai_provider";
      id?: string | null;
      name: string;
      base_url: string;
      model: string;
      api_format?: string | null;
      api_key?: string | null;
      clear_api_key?: boolean;
      set_active?: boolean;
    }
  | { type: "delete_ai_provider"; id: string }
  | { type: "set_translation_target_lang"; lang: string }
  | { type: "test_ai_provider"; id: string }
  | { type: "fetch_ai_models"; base_url: string; api_key?: string | null }
  | { type: "discover_mira"; base_url?: string | null }
  | { type: "fetch_provider_models"; provider_id: string }
  | {
      type: "set_web_search_config";
      enabled: boolean;
      provider: string;
      base_url?: string;
      allow_fetch?: boolean;
      api_key?: string | null;
      clear_api_key?: boolean;
    }
  | { type: "poll_async_results" }
  | { type: "run_ai_prompt"; mode: string; text: string; target_lang?: string | null }
  | { type: "cancel_ai_prompt" }
  | { type: "apply_ai_result"; action: string; text: string }
  | { type: "copy_text"; text: string }
  | { type: "set_scripts_config"; enabled: boolean; folder?: string | null }
  | { type: "refresh_scripts" }
  | { type: "open_data_dir" }
  | { type: "set_mft_acceleration"; enabled: boolean }
  | { type: "set_gemma_semantic_enabled"; enabled: boolean }
  | { type: "refresh_gemma_status" }
  | { type: "download_gemma_assets"; include_projector?: boolean }
  | { type: "cancel_gemma_download" }
  | { type: "delete_gemma_assets"; target: "text" | "image" | "all" }
  | { type: "trigger_gemma_index" }
  | { type: "open_gemma_dir" }
  | {
      type: "set_embedding_config";
      backend: string;
      local_openai_url: string;
      local_openai_model: string;
      gemma_mirror: string;
    }
  | { type: "test_local_openai_embedding"; url: string; model: string }
  | { type: "set_allow_lan_http"; enabled: boolean }
  | { type: "import_offline_gemma_file" }
  | { type: "set_auto_check_updates"; enabled: boolean }
  | { type: "set_update_channel"; channel: UpdateChannel }
  | { type: "check_for_updates" }
  | { type: "download_verified_update" }
  | { type: "open_releases_page" }
  | { type: "launch_verified_update" }
  | { type: "set_explorer_quicklook_enabled"; enabled: boolean }
  | { type: "set_indexing_paused"; paused: boolean }
  | { type: "set_file_indexing_enabled"; enabled: boolean }
  | { type: "set_allow_heavy_on_battery"; allow: boolean }
  | { type: "restart_watcher" }
  | { type: "request_content_scope_preview"; scope: IndexScopeView }
  | { type: "submit_script_argument"; script_id: string; argument: string }
  | { type: "open_snippets_with_prefill"; content: string }
  | { type: "open_context_menu_at"; index: number; expected_id?: string | null; results_gen?: number | null }
  | { type: "floating_preview_ready" }
  | { type: "start_panel_drag" }
  | { type: "reset_panel_position" }
  | {
      type: "start_file_drag";
      index: number;
      expected_id?: string | null;
      results_gen?: number | null;
      paths?: string[];
    }
  | {
      type: "save_custom_quicklink";
      id?: string | null;
      name: string;
      keyword: string;
      url_template: string;
      pinned?: boolean;
    }
  | { type: "delete_custom_quicklink"; id: string }
  | { type: "toggle_custom_quicklink_pin"; id: string }
  | { type: "unpin_app"; path: string }
  | { type: "open_agent_window"; initial_prompt?: string | null }
  | { type: "promote_qa_to_agent" }
  | { type: "agent_window_ready" }
  | { type: "agent_rpc"; request_id: string; payload_json: string }
  | {
      type: "agent_start_run";
      request_id: number;
      session_id?: string | null;
      prompt: string;
      workspace_dir?: string | null;
      active_skill?: string | null;
      attached_files?: string[];
    }
  | { type: "agent_search_files"; request_id: number; query: string; limit?: number | null }
  | { type: "agent_drop_files"; draft_id: number }
  | { type: "agent_approve"; run_id: string; approval_id: string; decision: string; note?: string | null }
  | { type: "agent_cancel"; run_id: string }
  | { type: "agent_pick_workspace" }
  | { type: "agent_set_approval_policy"; policy: string }
  | { type: "agent_set_thinking_level"; level: string }
  | { type: "agent_select_model"; provider_id?: string | null; model_override?: string | null }
  | { type: "agent_open_terminal"; command: string; cwd?: string | null }
  | { type: "ask_agent_with_files"; paths: string[]; prompt?: string | null }
  | { type: "complete_onboarding"; content_folders?: string[]; ai_preset?: string | null }
  | { type: "open_quick_tour" }
  | { type: "set_explorer_fayt_enabled"; enabled: boolean }
  | { type: "set_panel_layout"; density: "standard" | "compact"; custom_width?: number | null }
  | { type: "set_translation_prompt_config"; style: "standard" | "technical" | "polished"; custom_prompt?: string }
  | { type: "add_folder_to_index"; path: string }
  | { type: "load_more_images"; query?: string | null };

/** Messages pushed from Native Rust host -> WebView2 UI (`HostToUi`). */
export type HostToUi =
  | {
      type: "state_update";
      query: string;
      scope_stack: ScopeBreadcrumb[];
      results: ResultRow[];
      selected_index: number;
      panel_mode: string;
      overlay: OverlayState;
      file_dialog_banner: FileDialogBanner | null;
      quick_switch_folders: QuickSwitchFolder[];
      hotkey_status: HotKeyStatusView;
      default_file_action: DefaultFileAction;
      dark_mode: boolean;
      locale: string;
      index_status: IndexStatusView;
      captured_context?: CapturedContextView | null;
      pinned_snippets?: SnippetItemView[];
      theme_mode?: string;
      clipboard_items?: ClipboardItemView[];
      file_sort?: SearchSort;
      clipboard_sort?: SearchSort;
      clipboard_explicit_sort?: SearchSort | null;
      clipboard_migration_pending?: boolean;
      skip_clip_delete_confirmation?: boolean;
      backdrop_active?: boolean;
      show_onboarding?: boolean;
      query_gen?: number;
      results_gen?: number;
      force_query_sync?: boolean;
      wake_id?: number | null;
      has_more_images?: boolean;
      preserve_scroll?: boolean;
      panel_layout?: PanelLayoutMetrics;
      fayt_unindexed_folder?: string | null;
    }
  | {
      type: "results_update";
      query: string;
      scope_stack: ScopeBreadcrumb[];
      results: ResultRow[];
      selected_index: number;
      panel_mode: string;
      show_onboarding?: boolean;
      clipboard_items?: ClipboardItemView[];
      file_sort?: SearchSort;
      clipboard_sort?: SearchSort;
      clipboard_explicit_sort?: SearchSort | null;
      query_gen?: number;
      results_gen?: number;
      force_query_sync?: boolean;
      has_more_images?: boolean;
      preserve_scroll?: boolean;
      fayt_unindexed_folder?: string | null;
    }
  | { type: "clip_count"; request_id: number; count: number }
  | { type: "inline_preview_update"; state: PreviewUiState }
  | {
      type: "floating_preview_update";
      state: PreviewUiState;
      dark_mode: boolean;
      locale: string;
      from_explorer?: boolean;
    }
  | { type: "script_argument_prompt"; script_id: string; title: string; alias: string; placeholder: string }
  | { type: "selection_update"; selected_index: number }
  | { type: "icons_patched"; icons: Array<[string, string]> }
  | { type: "context_menu_update"; open: boolean; items: ContextActionItem[] }
  | { type: "toast"; message: string; is_error: boolean }
  | {
      type: "index_status_update";
      index_status: IndexStatusView;
      semantic_chunks?: number;
      image_vectors?: number;
    }
  | ({ type: "settings_snapshot" } & SettingsSnapshot)
  | { type: "ai_models_result"; models: string[]; error: string | null }
  | {
      type: "mira_discovery_result";
      ok: boolean;
      version?: string | null;
      openai_base_url?: string | null;
      auth_required?: boolean;
      local_models?: number;
      cloud_providers?: number;
      error?: string | null;
    }
  | {
      type: "provider_models_result";
      provider_id: string;
      models: string[];
      error?: string | null;
    }
  | ({ type: "ai_stream_update" } & TranslationStateView)
  | ({ type: "script_output" } & ScriptOutputView)
  | { type: "picked_folder"; target: string; path: string }
  | {
      type: "agent_init_state";
      dark_mode: boolean;
      locale: string;
      workspace_dir: string;
      approval_policy?: string;
      thinking_level?: string;
      providers?: TranslationProviderView[];
      selected_provider_id?: string | null;
      selected_model_override?: string | null;
      select_session_id?: string | null;
      backdrop_active?: boolean;
      draft_prompt?: string | null;
      attached_files?: string[];
    }
  | { type: "agent_search_files_result"; request_id: number; query: string; hits: AgentIndexedFileHit[] }
  | { type: "agent_dropped_files"; draft_id: number; accepted: string[]; rejected?: AgentRejectedFile[] }
  | { type: "agent_rpc_reply"; request_id: string; result_json?: string | null; error?: string | null }
  | { type: "agent_event"; request_id: number | null; event_json: string }
  | { type: "focus_search_input" }
  | { type: "show_quick_tour" };
