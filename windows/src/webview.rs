//! WebView2 host embedding, virtual origin mapping, and navigation lockdown.

/// Virtual HTTPS origin serving the embedded launcher UI bundle.
pub const UI_ORIGIN: &str = "https://lumen-ui.invalid";

/// Virtual HTTPS origin serving sanitized local document previews.
pub const PREVIEW_ORIGIN: &str = "https://lumen-local.invalid";
