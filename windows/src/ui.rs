//! Embedded static frontend assets served over `UI_ORIGIN`.

const INDEX_HTML: &str = include_str!("../ui/index.html");
const TOKENS_CSS: &str = include_str!("../ui/tokens.css");
const STYLES_CSS: &str = include_str!("../ui/styles.css");
const I18N_JS: &str = include_str!("../ui/i18n.js");
const KEYBINDINGS_JS: &str = include_str!("../ui/keybindings.js");
const APP_JS: &str = include_str!("../ui/app.js");
const SETTINGS_HTML: &str = include_str!("../ui/settings.html");
const SETTINGS_CSS: &str = include_str!("../ui/settings.css");
const SETTINGS_ASSIST_JS: &str = include_str!("../ui/settings-assist.js");
const SETTINGS_JS: &str = include_str!("../ui/settings.js");
const PREVIEW_HTML: &str = include_str!("../ui/preview.html");
const PREVIEW_CSS: &str = include_str!("../ui/preview.css");
const PREVIEW_JS: &str = include_str!("../ui/preview.js");
const AGENT_HTML: &str = include_str!("../ui/agent.html");
const AGENT_CSS: &str = include_str!("../ui/agent.css");
const AGENT_JS: &str = include_str!("../ui/agent.js");
const LUMEN_ICON_PNG: &[u8] = include_bytes!("../assets/lumen-128.png");

const UI_CSP_HEADER: &str = "default-src 'self'; img-src 'self' https://lumen-local.invalid data:; style-src 'self'; script-src 'self'; frame-src https://lumen-local.invalid; connect-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none';";

/// Returns the strict Content-Security-Policy header enforced on `UI_ORIGIN` responses.
pub fn ui_csp_header() -> &'static str {
    UI_CSP_HEADER
}

/// Serves an embedded UI asset with its UTF-8 or binary MIME type.
pub fn serve_ui_asset(path: &str) -> Option<(&'static str, &'static [u8])> {
    let path_only = path.split(['?', '#']).next().unwrap_or(path);
    let normalized = path_only.trim_start_matches('/');
    match normalized {
        "" | "index.html" => Some(("text/html; charset=utf-8", INDEX_HTML.as_bytes())),
        "tokens.css" => Some(("text/css; charset=utf-8", TOKENS_CSS.as_bytes())),
        "styles.css" => Some(("text/css; charset=utf-8", STYLES_CSS.as_bytes())),
        "i18n.js" => Some(("text/javascript; charset=utf-8", I18N_JS.as_bytes())),
        "keybindings.js" => Some(("text/javascript; charset=utf-8", KEYBINDINGS_JS.as_bytes())),
        "app.js" => Some(("text/javascript; charset=utf-8", APP_JS.as_bytes())),
        "settings.html" => Some(("text/html; charset=utf-8", SETTINGS_HTML.as_bytes())),
        "settings.css" => Some(("text/css; charset=utf-8", SETTINGS_CSS.as_bytes())),
        "settings-assist.js" => Some((
            "text/javascript; charset=utf-8",
            SETTINGS_ASSIST_JS.as_bytes(),
        )),
        "settings.js" => Some(("text/javascript; charset=utf-8", SETTINGS_JS.as_bytes())),
        "preview" | "preview.html" => Some(("text/html; charset=utf-8", PREVIEW_HTML.as_bytes())),
        "preview.css" => Some(("text/css; charset=utf-8", PREVIEW_CSS.as_bytes())),
        "preview.js" => Some(("text/javascript; charset=utf-8", PREVIEW_JS.as_bytes())),
        "agent" | "agent.html" => Some(("text/html; charset=utf-8", AGENT_HTML.as_bytes())),
        "agent.css" => Some(("text/css; charset=utf-8", AGENT_CSS.as_bytes())),
        "agent.js" => Some(("text/javascript; charset=utf-8", AGENT_JS.as_bytes())),
        "lumen-icon.png" => Some(("image/png", LUMEN_ICON_PNG)),
        rest if rest.starts_with("locales/") => {
            let filename = rest.trim_start_matches("locales/");
            if filename.ends_with(".js") {
                crate::i18n::serve_locale_js(filename)
                    .map(|bytes| ("text/javascript; charset=utf-8", bytes))
            } else {
                crate::i18n::serve_locale_json(filename)
                    .map(|bytes| ("application/json; charset=utf-8", bytes))
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_no_external_http_urls(asset_name: &str, content: &str) {
        let lower = content.to_ascii_lowercase();
        for scheme in ["http://", "https://"] {
            let mut offset = 0;
            while let Some(idx) = lower[offset..].find(scheme) {
                let abs = offset + idx;
                let tail = &lower[abs..];
                let allowed = tail.starts_with("https://lumen-local.invalid")
                    || tail.starts_with("http://127.0.0.1")
                    || tail.starts_with("http://www.w3.org/2000/svg");
                assert!(
                    allowed,
                    "{asset_name} contains disallowed external URL near {:?}",
                    &content[abs..content.len().min(abs + 48)]
                );
                offset = abs + scheme.len();
            }
        }
    }

    #[test]
    fn embedded_ui_assets_resolve_with_utf8_mime_types() {
        let (html_mime, html_bytes) = serve_ui_asset("").expect("root resolves to index.html");
        assert_eq!(html_mime, "text/html; charset=utf-8");
        assert!(!html_bytes.is_empty());
        // Regression guard: UI CSP enforces connect-src 'none', so i18n.js must load catalogs
        // via same-origin <script src="/locales/<lang>.js"> rather than fetch().
        assert!(
            !I18N_JS.contains("fetch("),
            "i18n.js must not call fetch() because UI_CSP_HEADER enforces connect-src 'none'"
        );
        for code in ["en", "zh-Hans", "zh-Hant", "ja", "ko", "fr", "de", "es"] {
            let (mime, bytes) =
                serve_ui_asset(&format!("/locales/{code}.js")).expect("locale js asset");
            assert_eq!(mime, "text/javascript; charset=utf-8");
            assert!(!bytes.is_empty());
        }

        let (index_mime, index_bytes) =
            serve_ui_asset("/index.html?v=1").expect("index.html resolves");
        assert_eq!(index_mime, html_mime);
        assert_eq!(index_bytes, html_bytes);

        let (tokens_mime, tokens_bytes) =
            serve_ui_asset("/tokens.css").expect("tokens.css resolves");
        assert_eq!(tokens_mime, "text/css; charset=utf-8");
        assert!(!tokens_bytes.is_empty());

        let (css_mime, css_bytes) = serve_ui_asset("/styles.css").expect("styles.css resolves");
        assert_eq!(css_mime, "text/css; charset=utf-8");
        assert!(!css_bytes.is_empty());

        let (js_mime, js_bytes) = serve_ui_asset("app.js").expect("app.js resolves");
        assert_eq!(js_mime, "text/javascript; charset=utf-8");
        assert!(!js_bytes.is_empty());

        let (settings_html_mime, settings_html_bytes) =
            serve_ui_asset("/settings.html#ai").expect("settings.html resolves");
        assert_eq!(settings_html_mime, "text/html; charset=utf-8");
        assert!(!settings_html_bytes.is_empty());

        let (settings_css_mime, settings_css_bytes) =
            serve_ui_asset("/settings.css").expect("settings.css resolves");
        assert_eq!(settings_css_mime, "text/css; charset=utf-8");
        assert!(!settings_css_bytes.is_empty());

        let (settings_js_mime, settings_js_bytes) =
            serve_ui_asset("/settings.js").expect("settings.js resolves");
        assert_eq!(settings_js_mime, "text/javascript; charset=utf-8");
        assert!(!settings_js_bytes.is_empty());

        let (settings_assist_mime, settings_assist_bytes) =
            serve_ui_asset("/settings-assist.js").expect("settings-assist.js resolves");
        assert_eq!(settings_assist_mime, "text/javascript; charset=utf-8");
        assert!(!settings_assist_bytes.is_empty());

        let (preview_html_mime, preview_html_bytes) =
            serve_ui_asset("/preview.html").expect("preview.html resolves");
        assert_eq!(preview_html_mime, "text/html; charset=utf-8");
        assert!(!preview_html_bytes.is_empty());
        let (preview_alias_mime, preview_alias_bytes) =
            serve_ui_asset("preview").expect("preview path alias resolves");
        assert_eq!(preview_alias_mime, preview_html_mime);
        assert_eq!(preview_alias_bytes, preview_html_bytes);

        let (preview_css_mime, preview_css_bytes) =
            serve_ui_asset("/preview.css").expect("preview.css resolves");
        assert_eq!(preview_css_mime, "text/css; charset=utf-8");
        assert!(!preview_css_bytes.is_empty());

        let (preview_js_mime, preview_js_bytes) =
            serve_ui_asset("/preview.js").expect("preview.js resolves");
        assert_eq!(preview_js_mime, "text/javascript; charset=utf-8");
        assert!(!preview_js_bytes.is_empty());

        let (icon_mime, icon_bytes) =
            serve_ui_asset("/lumen-icon.png").expect("lumen-icon.png resolves");
        assert_eq!(icon_mime, "image/png");
        assert!(icon_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));

        assert!(serve_ui_asset("../protocol.rs").is_none());
        assert!(serve_ui_asset("unknown.js").is_none());
    }

    #[test]
    fn embedded_bundle_has_strict_csp_and_zero_external_network_refs() {
        let csp = ui_csp_header();
        assert!(csp.contains("default-src 'self'"));
        assert!(csp.contains("img-src 'self' https://lumen-local.invalid data:"));
        assert!(csp.contains("style-src 'self'"));
        assert!(csp.contains("script-src 'self'"));
        assert!(csp.contains("frame-src https://lumen-local.invalid"));
        assert!(csp.contains("connect-src 'none'"));
        assert!(csp.contains("object-src 'none'"));
        assert!(csp.contains("base-uri 'none'"));
        assert!(csp.contains("form-action 'none'"));
        assert!(!csp.contains("'unsafe-inline'"));
        assert!(!csp.contains("'unsafe-eval'"));

        for (name, html, css_href, js_src) in [
            ("index.html", INDEX_HTML, "styles.css", "app.js"),
            (
                "settings.html",
                SETTINGS_HTML,
                "settings.css",
                "settings.js",
            ),
            ("preview.html", PREVIEW_HTML, "preview.css", "preview.js"),
            ("agent.html", AGENT_HTML, "agent.css", "agent.js"),
        ] {
            assert!(html.contains("http-equiv=\"Content-Security-Policy\""));
            assert!(html.contains(csp), "{name} missing strict CSP");
            assert!(
                html.contains("<link rel=\"stylesheet\" href=\"tokens.css\" />"),
                "{name} missing shared tokens.css stylesheet link"
            );
            assert!(
                html.contains(&format!("<link rel=\"stylesheet\" href=\"{css_href}\" />")),
                "{name} missing local stylesheet link"
            );
            assert!(
                html.contains(&format!("<script defer src=\"{js_src}\"></script>")),
                "{name} missing local script tag"
            );

            let lower_html = html.to_ascii_lowercase();
            assert!(!lower_html.contains("<script src=\"http"));
            assert!(!lower_html.contains("<link rel=\"stylesheet\" href=\"http"));
            assert!(!lower_html.contains("<style"));
            assert!(!lower_html.contains(" style=\""));
            assert_no_external_http_urls(name, html);
        }

        for (name, css) in [
            ("tokens.css", TOKENS_CSS),
            ("styles.css", STYLES_CSS),
            ("settings.css", SETTINGS_CSS),
            ("preview.css", PREVIEW_CSS),
            ("agent.css", AGENT_CSS),
        ] {
            let lower_css = css.to_ascii_lowercase();
            assert!(!lower_css.contains("@import"), "{name} must not @import");
            assert!(
                !lower_css.contains("http://"),
                "{name} must not use http://"
            );
            assert!(
                !lower_css.contains("https://"),
                "{name} must not use https://"
            );
        }

        let lower_tokens = TOKENS_CSS.to_ascii_lowercase();
        assert!(lower_tokens.contains("#faf8f5"));
        assert!(lower_tokens.contains("#18181b"));

        let lower_styles = STYLES_CSS.to_ascii_lowercase();
        assert!(lower_styles.contains("var(--lumen-canvas"));
        assert!(lower_styles.contains("#faf8f5"));

        let lower_settings_css = SETTINGS_CSS.to_ascii_lowercase();
        assert!(lower_settings_css.contains("var(--lumen-canvas"));
        assert!(lower_settings_css.contains("#faf8f5"));

        assert_no_external_http_urls("keybindings.js", KEYBINDINGS_JS);
        assert_no_external_http_urls("settings-assist.js", SETTINGS_ASSIST_JS);
        assert_no_external_http_urls("app.js", APP_JS);
        assert_no_external_http_urls("settings.js", SETTINGS_JS);
        assert_no_external_http_urls("preview.js", PREVIEW_JS);
        assert_no_external_http_urls("agent.js", AGENT_JS);

        let lower_preview_css = PREVIEW_CSS.to_ascii_lowercase();
        assert!(lower_preview_css.contains("var(--lumen-canvas"));
        assert!(lower_preview_css.contains("#faf8f5"));
    }

    #[test]
    fn embedded_js_exposes_ime_composition_and_webview_bridge_hooks() {
        assert!(APP_JS.contains("compositionstart"));
        assert!(APP_JS.contains("compositionend"));
        assert!(APP_JS.contains("ime_composition"));
        assert!(APP_JS.contains("chrome.webview"));
        assert!(APP_JS.contains("postMessage"));

        for msg_type in [
            "\"ready\"",
            "\"query_changed\"",
            "\"move_selection\"",
            "\"activate\"",
            "\"toggle_context_menu\"",
            "\"run_context_action\"",
            "\"run_quick_action\"",
            "\"push_folder_scope\"",
            "\"pop_folder_scope\"",
            "\"toggle_inline_preview\"",
            "\"open_floating_preview\"",
            "\"close_panel\"",
            "\"quick_switch_select\"",
            "\"quick_switch_dismiss\"",
            "\"preview_sheet_select\"",
            "\"open_settings\"",
            "\"strip_captured_context\"",
            "\"hydrate_and_preview\"",
            "\"cancel_preview_hydration\"",
            "\"open_citation_preview\"",
            "\"run_ai_prompt\"",
            "\"cancel_ai_prompt\"",
            "\"apply_ai_result\"",
            "\"start_panel_drag\"",
            "\"reset_panel_position\"",
            "\"start_file_drag\"",
            "\"ask_agent_with_files\"",
            "\"complete_onboarding\"",
        ] {
            assert!(
                APP_JS.contains(msg_type),
                "app.js missing UiToHost type {msg_type}"
            );
        }
        assert!(
            !APP_JS.contains("send({"),
            "app.js must call postToHost(...) rather than undefined send(...)"
        );
        assert!(
            APP_JS.contains("renderQaMarkdown("),
            "app.js must render qa output with Markdown"
        );
        assert!(
            !APP_JS.contains("innerHTML"),
            "app.js must construct Markdown DOM safely without innerHTML"
        );
        assert!(
            STYLES_CSS.contains(".panel-output-text.is-markdown"),
            "styles.css must style rendered qa Markdown output"
        );

        for host_type in [
            "\"state_update\"",
            "\"results_update\"",
            "\"inline_preview_update\"",
            "\"ai_stream_update\"",
            "\"script_output\"",
            "\"context_menu_update\"",
            "\"show_quick_tour\"",
            "\"toast\"",
        ] {
            assert!(
                APP_JS.contains(host_type),
                "app.js missing HostToUi type {host_type}"
            );
        }

        assert!(SETTINGS_JS.contains("chrome.webview"));
        assert!(SETTINGS_JS.contains("postMessage"));
        assert!(SETTINGS_JS.contains("compositionstart"));
        assert!(SETTINGS_JS.contains("compositionend"));

        for msg_type in [
            "\"request_settings_snapshot\"",
            "\"set_hotkey\"",
            "\"set_tiling_hotkey\"",
            "\"set_panel_keybinding_recording\"",
            "\"set_keybinding\"",
            "\"reset_keybinding\"",
            "\"reset_all_keybindings\"",
            "\"dismiss_keybinding_conflict\"",
            "\"set_launch_at_login\"",
            "\"set_theme_mode\"",
            "\"set_locale\"",
            "\"set_default_file_action\"",
            "\"set_selection_enabled\"",
            "\"set_clipboard_config\"",
            "\"set_clipboard_sensitive_ttl\"",
            "\"clipboard_action\"",
            "\"set_browser_tabs_blend_enabled\"",
            "\"set_bookmarks_enabled\"",
            "\"open_quick_tour\"",
            "\"set_currency_auto_refresh\"",
            "\"refresh_currency_rates\"",
            "\"pick_folder_for\"",
            "\"apply_index_scope\"",
            "\"trigger_reindex\"",
            "\"volume_action\"",
            "\"save_ai_provider\"",
            "\"delete_ai_provider\"",
            "\"fetch_ai_models\"",
            "\"test_ai_provider\"",
            "\"set_translation_target_lang\"",
            "\"set_folder_alias\"",
            "\"remove_folder_alias\"",
            "\"add_quick_switch_pin\"",
            "\"remove_quick_switch_pin\"",
            "\"save_snippet\"",
            "\"delete_snippet\"",
            "\"toggle_snippet_pin\"",
            "\"set_scripts_config\"",
            "\"refresh_scripts\"",
            "\"pick_file_for_diagnosis\"",
            "\"open_data_dir\"",
            "\"set_update_channel\"",
            "\"copy_text\"",
            "\"save_custom_quicklink\"",
            "\"delete_custom_quicklink\"",
            "\"toggle_custom_quicklink_pin\"",
            "\"unpin_app\"",
        ] {
            assert!(
                SETTINGS_JS.contains(msg_type),
                "settings.js missing UiToHost type {msg_type}"
            );
        }

        for host_type in [
            "\"settings_snapshot\"",
            "\"picked_folder\"",
            "\"ai_models_result\"",
            "\"toast\"",
        ] {
            assert!(
                SETTINGS_JS.contains(host_type),
                "settings.js missing HostToUi type {host_type}"
            );
        }

        assert!(
            !KEYBINDINGS_JS.contains("innerHTML"),
            "keybindings.js must never use innerHTML"
        );
        assert!(
            !SETTINGS_ASSIST_JS.contains("innerHTML"),
            "settings-assist.js must never use innerHTML"
        );
        assert!(
            !SETTINGS_JS.contains("innerHTML"),
            "settings.js must construct DOM safely without innerHTML"
        );
        assert!(SETTINGS_HTML.contains("update-channel-select"));
        assert!(SETTINGS_HTML.contains("update-copy-error-btn"));
        assert!(SETTINGS_HTML.contains("用爱和"));
        assert!(SETTINGS_HTML.contains("Built with love and"));
        assert!(SETTINGS_HTML.contains("Gemini"));
        assert!(SETTINGS_HTML.contains("打造"));
        assert!(!SETTINGS_JS.contains("if (!recordingHotkey || isImeActive(e))"));

        for id in [
            "ql-frame",
            "ql-pdf-prev",
            "ql-pdf-indicator",
            "ql-pdf-next",
            "ql-open-btn",
            "ql-close-btn",
            "ql-hydrate-btn",
            "ql-cancel-btn",
        ] {
            assert!(PREVIEW_HTML.contains(id), "preview.html missing #{id}");
        }
        assert!(PREVIEW_HTML.contains("sandbox=\"allow-scripts\""));
        assert!(PREVIEW_JS.contains("chrome.webview"));
        assert!(PREVIEW_JS.contains("postMessage"));
        for msg_type in [
            "\"floating_preview_update\"",
            "\"floating_preview_ready\"",
            "\"preview_pdf_page\"",
            "\"hydrate_and_preview\"",
            "\"cancel_preview_hydration\"",
            "\"close_floating_preview\"",
            "\"run_context_action\"",
        ] {
            assert!(
                PREVIEW_JS.contains(msg_type),
                "preview.js missing message type {msg_type}"
            );
        }

        // Regression guard against undefined JS helper calls and LumenI18n.t(key) misuse across all embedded scripts.
        for (name, js) in [
            ("app.js", APP_JS),
            ("settings.js", SETTINGS_JS),
            ("preview.js", PREVIEW_JS),
        ] {
            for forbidden in [
                "isClipboardMode(",
                "renderPreview(",
                "renderSnapshot(",
                "LumenI18n.t(\"filter.",
                "LumenI18n.t(\"rag.",
                "LumenI18n.t(\"gemma.",
                "LumenI18n.t(\"footer.",
                "LumenI18n.t(\"discovery.",
            ] {
                assert!(
                    !js.contains(forbidden),
                    "{name} contains broken call `{forbidden}`"
                );
            }
        }
        assert!(APP_JS.contains("backdrop-active"));
        assert!(SETTINGS_JS.contains("backdrop-active"));
        assert!(STYLES_CSS.contains("html.backdrop-active"));
        assert!(STYLES_CSS.contains(".main-body.is-context-open > :not(.context-overlay)"));
        assert!(APP_JS.contains("is-context-open"));
        assert!(SETTINGS_CSS.contains("html.backdrop-active"));
        assert!(AGENT_CSS.contains("html.backdrop-active"));
        assert!(AGENT_JS.contains("backdrop-active"));
        assert!(AGENT_JS.contains("draft_prompt"));
        assert!(
            AGENT_JS.contains("window.LumenI18n.tKey"),
            "agent.js must resolve locale keys via LumenI18n.tKey(...), never LumenI18n.t(...)"
        );
        assert!(
            !AGENT_JS.contains("LumenI18n.t("),
            "agent.js must not call LumenI18n.t(key) which leaks raw keys in zh-Hans"
        );
        assert!(
            AGENT_HTML.contains("/lumen-icon.png"),
            "agent.html must render the Lumen origami deer logo"
        );
        assert!(INDEX_HTML.contains("context-quick-actions"));
        assert!(INDEX_HTML.contains("multi-select-bar"));
        assert!(INDEX_HTML.contains("onboarding-card"));
        assert!(STYLES_CSS.contains("--lumen-motion-fast"));
        assert!(AGENT_CSS.contains("--lumen-motion-fast"));
    }

    #[test]
    fn settings_catalog_anchors_and_help_ids_match_settings_html() {
        use lumen_domain::keybindings::Platform;
        use lumen_domain::settings_catalog::{entries_for_platform, help_for_platform};
        use std::collections::HashSet;

        assert!(
            SETTINGS_HTML.contains("<script defer src=\"settings-assist.js\"></script>"),
            "settings.html must load settings-assist.js"
        );
        assert!(SETTINGS_HTML.contains("id=\"settings-search-input\""));
        assert!(SETTINGS_HTML.contains("id=\"settings-help-popover\""));

        // 1. Every Windows search catalog anchor_id must exist in settings.html.
        for entry in entries_for_platform(Platform::Windows) {
            let needle = format!("id=\"{}\"", entry.anchor_id);
            assert!(
                SETTINGS_HTML.contains(&needle),
                "settings.html missing anchor `{needle}` required by catalog entry `{}`",
                entry.id
            );
        }

        // 2. Every data-help-id in settings.html must resolve in Windows help catalog,
        //    and every Windows help topic must be wired into settings.html.
        let valid_help: HashSet<String> = help_for_platform(Platform::Windows)
            .into_iter()
            .map(|h| h.id)
            .collect();
        let mut html_help = HashSet::new();
        let marker = "data-help-id=\"";
        let mut offset = 0;
        while let Some(pos) = SETTINGS_HTML[offset..].find(marker) {
            let start = offset + pos + marker.len();
            let end = SETTINGS_HTML[start..]
                .find('"')
                .expect("closing quote for data-help-id");
            let hid = &SETTINGS_HTML[start..start + end];
            assert!(
                valid_help.contains(hid),
                "settings.html references unknown Windows help_id `{hid}`"
            );
            html_help.insert(hid.to_string());
            offset = start + end + 1;
        }
        assert!(
            html_help.len() >= 15,
            "expected >=15 contextual help buttons in settings.html, found {}",
            html_help.len()
        );
        for required in &valid_help {
            assert!(
                html_help.contains(required),
                "Windows help topic `{required}` is not mounted in settings.html"
            );
        }
    }
}
