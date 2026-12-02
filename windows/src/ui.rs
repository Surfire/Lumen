//! Embedded static frontend assets served over `UI_ORIGIN`.

const INDEX_HTML: &str = include_str!("../ui/index.html");
const STYLES_CSS: &str = include_str!("../ui/styles.css");
const APP_JS: &str = include_str!("../ui/app.js");

const UI_CSP_HEADER: &str = "default-src 'self'; img-src 'self' https://lumen-local.invalid data:; style-src 'self'; script-src 'self'; frame-src https://lumen-local.invalid; connect-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none';";

/// Returns the strict Content-Security-Policy header enforced on `UI_ORIGIN` responses.
pub fn ui_csp_header() -> &'static str {
    UI_CSP_HEADER
}

/// Serves an embedded UI asset (`index.html`, `styles.css`, `app.js`) with its UTF-8 MIME type.
pub fn serve_ui_asset(path: &str) -> Option<(&'static str, &'static [u8])> {
    let path_only = path.split(['?', '#']).next().unwrap_or(path);
    let normalized = path_only.trim_start_matches('/');
    match normalized {
        "" | "index.html" => Some(("text/html; charset=utf-8", INDEX_HTML.as_bytes())),
        "styles.css" => Some(("text/css; charset=utf-8", STYLES_CSS.as_bytes())),
        "app.js" => Some(("application/javascript; charset=utf-8", APP_JS.as_bytes())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_ui_assets_resolve_with_utf8_mime_types() {
        let (html_mime, html_bytes) = serve_ui_asset("").expect("root resolves to index.html");
        assert_eq!(html_mime, "text/html; charset=utf-8");
        assert!(!html_bytes.is_empty());

        let (index_mime, index_bytes) =
            serve_ui_asset("/index.html?v=1").expect("index.html resolves");
        assert_eq!(index_mime, html_mime);
        assert_eq!(index_bytes, html_bytes);

        let (css_mime, css_bytes) = serve_ui_asset("/styles.css").expect("styles.css resolves");
        assert_eq!(css_mime, "text/css; charset=utf-8");
        assert!(!css_bytes.is_empty());

        let (js_mime, js_bytes) = serve_ui_asset("app.js").expect("app.js resolves");
        assert_eq!(js_mime, "application/javascript; charset=utf-8");
        assert!(!js_bytes.is_empty());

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

        assert!(INDEX_HTML.contains("http-equiv=\"Content-Security-Policy\""));
        assert!(INDEX_HTML.contains(csp));
        assert!(INDEX_HTML.contains("<link rel=\"stylesheet\" href=\"styles.css\" />"));
        assert!(INDEX_HTML.contains("<script defer src=\"app.js\"></script>"));

        let lower_html = INDEX_HTML.to_ascii_lowercase();
        assert!(!lower_html.contains("<script src=\"http"));
        assert!(!lower_html.contains("<link rel=\"stylesheet\" href=\"http"));
        assert!(!lower_html.contains("<style"));
        assert!(!lower_html.contains(" style=\""));

        let lower_css = STYLES_CSS.to_ascii_lowercase();
        assert!(!lower_css.contains("@import"));
        assert!(!lower_css.contains("http://"));
        assert!(!lower_css.contains("https://"));
        assert!(lower_css.contains("#f7f3ec"));
        assert!(lower_css.contains("#1c1b18"));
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
            "\"push_folder_scope\"",
            "\"pop_folder_scope\"",
            "\"toggle_inline_preview\"",
            "\"open_floating_preview\"",
            "\"close_panel\"",
            "\"quick_switch_select\"",
            "\"quick_switch_dismiss\"",
            "\"preview_sheet_select\"",
        ] {
            assert!(
                APP_JS.contains(msg_type),
                "app.js missing UiToHost type {msg_type}"
            );
        }
    }
}
