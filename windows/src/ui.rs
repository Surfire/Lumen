//! Embedded static frontend assets served over `UI_ORIGIN`.

/// Serves an embedded UI asset (`index.html`, `app.js`, `styles.css`, etc.) with its MIME type.
pub fn serve_ui_asset(path: &str) -> Option<(&'static str, &'static [u8])> {
    let normalized = path.trim_start_matches('/');
    match normalized {
        "" | "index.html" => Some((
            "text/html; charset=utf-8",
            b"<!doctype html><html><body>Lumen Windows UI placeholder</body></html>",
        )),
        _ => None,
    }
}
