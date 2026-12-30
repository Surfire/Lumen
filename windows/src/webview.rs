//! WebView2 host embedding, virtual origin mapping, and navigation lockdown.

use crate::preview::{PreviewResourceRegistry, is_allowed_webview_url};
use crate::protocol::UiToHost;
use anyhow::Result;
use std::path::{Path, PathBuf};

pub use lumen_win_foundation::shared::{PREVIEW_ORIGIN, UI_ORIGIN};

/// Result of resolving a virtual WebView2 resource request locally without network access.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VirtualResponse {
    pub status: u16,
    pub reason: &'static str,
    pub headers: String,
    pub body: Vec<u8>,
}

impl VirtualResponse {
    fn forbidden() -> Self {
        Self {
            status: 403,
            reason: "Forbidden",
            headers: "Content-Type: text/plain; charset=utf-8\r\nCache-Control: no-store"
                .to_string(),
            body: Vec::new(),
        }
    }

    fn not_found() -> Self {
        Self {
            status: 404,
            reason: "Not Found",
            headers: "Content-Type: text/plain; charset=utf-8\r\nCache-Control: no-store"
                .to_string(),
            body: Vec::new(),
        }
    }

    fn ok(mime: &str, body: Vec<u8>, csp: Option<&str>) -> Self {
        let mut headers = format!(
            "Content-Type: {mime}\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store"
        );
        if let Some(policy) = csp {
            headers.push_str("\r\nContent-Security-Policy: ");
            headers.push_str(policy);
        }
        Self {
            status: 200,
            reason: "OK",
            headers,
            body,
        }
    }

    fn ok_preview(mime: &str, body: Vec<u8>) -> Self {
        let len = body.len();
        Self {
            status: 200,
            reason: "OK",
            headers: format!(
                "Content-Type: {mime}\r\nContent-Length: {len}\r\nAccept-Ranges: bytes\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nCross-Origin-Resource-Policy: cross-origin\r\nAccess-Control-Allow-Origin: *"
            ),
            body,
        }
    }

    fn partial_preview(mime: &str, body: Vec<u8>, start: usize, end: usize, total: usize) -> Self {
        let len = body.len();
        Self {
            status: 206,
            reason: "Partial Content",
            headers: format!(
                "Content-Type: {mime}\r\nContent-Length: {len}\r\nContent-Range: bytes {start}-{end}/{total}\r\nAccept-Ranges: bytes\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nCross-Origin-Resource-Policy: cross-origin\r\nAccess-Control-Allow-Origin: *"
            ),
            body,
        }
    }

    fn ok_preview_cacheable(mime: &str, body: Vec<u8>) -> Self {
        let len = body.len();
        Self {
            status: 200,
            reason: "OK",
            headers: format!(
                "Content-Type: {mime}\r\nContent-Length: {len}\r\nAccept-Ranges: bytes\r\nX-Content-Type-Options: nosniff\r\nCache-Control: private, max-age=300\r\nCross-Origin-Resource-Policy: cross-origin\r\nAccess-Control-Allow-Origin: *"
            ),
            body,
        }
    }

    fn range_not_satisfiable(total: usize) -> Self {
        Self {
            status: 416,
            reason: "Range Not Satisfiable",
            headers: format!(
                "Content-Type: text/plain; charset=utf-8\r\nContent-Range: bytes */{total}\r\nAccept-Ranges: bytes\r\nCache-Control: no-store"
            ),
            body: Vec::new(),
        }
    }
}

fn ui_ok_headers(mime: &str, csp: Option<&str>) -> String {
    let mut headers = format!(
        "Content-Type: {mime}\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store"
    );
    if let Some(policy) = csp {
        headers.push_str("\r\nContent-Security-Policy: ");
        headers.push_str(policy);
    }
    headers
}

fn preview_ok_headers(mime: &str, len: usize) -> String {
    format!(
        "Content-Type: {mime}\r\nContent-Length: {len}\r\nAccept-Ranges: bytes\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nCross-Origin-Resource-Policy: cross-origin\r\nAccess-Control-Allow-Origin: *"
    )
}

fn preview_partial_headers(
    mime: &str,
    len: usize,
    start: usize,
    end: usize,
    total: usize,
) -> String {
    format!(
        "Content-Type: {mime}\r\nContent-Length: {len}\r\nContent-Range: bytes {start}-{end}/{total}\r\nAccept-Ranges: bytes\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nCross-Origin-Resource-Policy: cross-origin\r\nAccess-Control-Allow-Origin: *"
    )
}

fn preview_cacheable_headers(mime: &str, len: usize) -> String {
    format!(
        "Content-Type: {mime}\r\nContent-Length: {len}\r\nAccept-Ranges: bytes\r\nX-Content-Type-Options: nosniff\r\nCache-Control: private, max-age=300\r\nCross-Origin-Resource-Policy: cross-origin\r\nAccess-Control-Allow-Origin: *"
    )
}

fn range_not_satisfiable_headers(total: usize) -> String {
    format!(
        "Content-Type: text/plain; charset=utf-8\r\nContent-Range: bytes */{total}\r\nAccept-Ranges: bytes\r\nCache-Control: no-store"
    )
}

const PLAIN_NO_STORE_HEADERS: &str =
    "Content-Type: text/plain; charset=utf-8\r\nCache-Control: no-store";

/// Resolves a `UI_ORIGIN` asset request without copying its static byte slice or locking the preview registry.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn with_ui_asset_response_slice<R>(
    subpath: &str,
    f: impl FnOnce(u16, &'static str, &str, Option<&[u8]>) -> R,
) -> R {
    if has_invalid_subpath(subpath) {
        return f(403, "Forbidden", PLAIN_NO_STORE_HEADERS, None);
    }
    let asset_path = if subpath.is_empty() {
        "index.html"
    } else {
        subpath
    };
    match crate::ui::serve_ui_asset(asset_path) {
        Some((mime, bytes)) => {
            let csp = mime
                .starts_with("text/html")
                .then_some(crate::ui::ui_csp_header());
            let headers = ui_ok_headers(mime, csp);
            let body = (!bytes.is_empty()).then_some(bytes);
            f(200, "OK", &headers, body)
        }
        None => f(404, "Not Found", PLAIN_NO_STORE_HEADERS, None),
    }
}

/// Resolves a `PREVIEW_ORIGIN` (or `UI_ORIGIN`) virtual request by borrowing the response bytes
/// directly (`&bytes[start..=end]` for HTTP `Range` responses) with zero intermediate `.to_vec()` copies.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn with_virtual_response_slice<R>(
    uri: &str,
    range_header: Option<&str>,
    registry: &PreviewResourceRegistry,
    f: impl FnOnce(u16, &'static str, &str, Option<&[u8]>) -> R,
) -> R {
    if !is_allowed_webview_url(uri) {
        return f(403, "Forbidden", PLAIN_NO_STORE_HEADERS, None);
    }
    if let Some(subpath) = extract_origin_subpath(uri, UI_ORIGIN) {
        return with_ui_asset_response_slice(subpath, f);
    }
    if let Some(subpath) = extract_origin_subpath(uri, PREVIEW_ORIGIN) {
        if subpath.is_empty() || has_invalid_subpath(subpath) {
            return f(404, "Not Found", PLAIN_NO_STORE_HEADERS, None);
        }
        if let Some(icon_key) = subpath.strip_prefix("icon/") {
            if !icon_key.is_empty() && !icon_key.contains('/') {
                return match registry.get_icon(icon_key) {
                    Some(png_bytes) => {
                        let headers = preview_cacheable_headers("image/png", png_bytes.len());
                        let body = (!png_bytes.is_empty()).then_some(png_bytes);
                        f(200, "OK", &headers, body)
                    }
                    None => f(404, "Not Found", PLAIN_NO_STORE_HEADERS, None),
                };
            }
            return f(404, "Not Found", PLAIN_NO_STORE_HEADERS, None);
        }
        let found = registry.get(subpath).or_else(|| {
            subpath
                .strip_prefix("preview/")
                .and_then(|token| registry.get(token))
        });
        return match found {
            Some((mime, bytes)) => {
                if let Some(hdr) = range_header
                    && let Some(parsed) = parse_single_byte_range(hdr, bytes.len())
                {
                    return match parsed {
                        ParsedByteRange::Satisfiable(start, end) => {
                            let slice = &bytes[start..=end];
                            let headers =
                                preview_partial_headers(mime, slice.len(), start, end, bytes.len());
                            f(206, "Partial Content", &headers, Some(slice))
                        }
                        ParsedByteRange::Unsatisfiable => {
                            let headers = range_not_satisfiable_headers(bytes.len());
                            f(416, "Range Not Satisfiable", &headers, None)
                        }
                    };
                }
                let headers = preview_ok_headers(mime, bytes.len());
                let body = (!bytes.is_empty()).then_some(bytes);
                f(200, "OK", &headers, body)
            }
            None => f(404, "Not Found", PLAIN_NO_STORE_HEADERS, None),
        };
    }
    f(403, "Forbidden", PLAIN_NO_STORE_HEADERS, None)
}

enum ParsedByteRange {
    Satisfiable(usize, usize),
    Unsatisfiable,
}

fn parse_single_byte_range(header: &str, total_len: usize) -> Option<ParsedByteRange> {
    let trimmed = header.trim();
    let prefix = trimmed.get(..6)?;
    if !prefix.eq_ignore_ascii_case("bytes=") {
        return None;
    }
    let spec = trimmed[6..].trim();
    if spec.contains(',') {
        return None;
    }
    let (start_s, end_s) = spec.split_once('-')?;
    let start_s = start_s.trim();
    let end_s = end_s.trim();
    if start_s.is_empty() && end_s.is_empty() {
        return None;
    }
    if total_len == 0 {
        return Some(ParsedByteRange::Unsatisfiable);
    }
    if start_s.is_empty() {
        let suffix: usize = end_s.parse().ok()?;
        if suffix == 0 {
            return Some(ParsedByteRange::Unsatisfiable);
        }
        let start = total_len.saturating_sub(suffix);
        return Some(ParsedByteRange::Satisfiable(start, total_len - 1));
    }
    let start: usize = start_s.parse().ok()?;
    if start >= total_len {
        return Some(ParsedByteRange::Unsatisfiable);
    }
    if end_s.is_empty() {
        return Some(ParsedByteRange::Satisfiable(start, total_len - 1));
    }
    let raw_end: usize = end_s.parse().ok()?;
    if raw_end < start {
        return Some(ParsedByteRange::Unsatisfiable);
    }
    Some(ParsedByteRange::Satisfiable(
        start,
        raw_end.min(total_len - 1),
    ))
}

/// Reads a registered on-demand resident file reference (`PREVIEW_ORIGIN/res/cb-*`, etc.)
/// off the registry mutex while re-enforcing non-symlink / non-cloud-placeholder bounds.
fn serve_resident_file_response(
    mime: &str,
    path: &Path,
    max_bytes: usize,
    range_header: Option<&str>,
) -> VirtualResponse {
    if crate::preview::is_path_cloud_placeholder_or_disallowed(path) {
        return VirtualResponse::not_found();
    }
    let bytes = match crate::preview::read_resident_bounded(path, max_bytes) {
        crate::preview::ResidentRead::Bytes(b) if !b.is_empty() => b,
        _ => return VirtualResponse::not_found(),
    };
    if let Some(hdr) = range_header
        && let Some(parsed) = parse_single_byte_range(hdr, bytes.len())
    {
        return match parsed {
            ParsedByteRange::Satisfiable(start, end) => VirtualResponse::partial_preview(
                mime,
                bytes[start..=end].to_vec(),
                start,
                end,
                bytes.len(),
            ),
            ParsedByteRange::Unsatisfiable => VirtualResponse::range_not_satisfiable(bytes.len()),
        };
    }
    VirtualResponse::ok_preview_cacheable(mime, bytes)
}

/// Resolves a WebView2 request, including lock-free UI_ORIGIN assets, lazy per-page PDF rasterization,
/// and on-demand resident file streaming (e.g. clipboard images `/res/cb-*`) outside the mutex.
pub fn resolve_virtual_request_lazy(
    uri: &str,
    range_header: Option<&str>,
    registry: &std::sync::Arc<std::sync::Mutex<PreviewResourceRegistry>>,
) -> VirtualResponse {
    if !is_allowed_webview_url(uri) {
        return VirtualResponse::forbidden();
    }
    if let Some(subpath) = extract_origin_subpath(uri, UI_ORIGIN) {
        if has_invalid_subpath(subpath) {
            return VirtualResponse::forbidden();
        }
        let asset_path = if subpath.is_empty() {
            "index.html"
        } else {
            subpath
        };
        return match crate::ui::serve_ui_asset(asset_path) {
            Some((mime, bytes)) => {
                let csp = mime
                    .starts_with("text/html")
                    .then_some(crate::ui::ui_csp_header());
                VirtualResponse::ok(mime, bytes.to_vec(), csp)
            }
            None => VirtualResponse::not_found(),
        };
    }
    if let Some(subpath) = extract_origin_subpath(uri, PREVIEW_ORIGIN)
        && !subpath.is_empty()
        && !has_invalid_subpath(subpath)
    {
        if let Some(icon_key) = subpath.strip_prefix("icon/") {
            if !icon_key.is_empty() && !icon_key.contains('/') {
                let bytes_opt = match registry.lock() {
                    Ok(guard) => guard.get_icon(icon_key).map(|b| b.to_vec()),
                    Err(_) => return VirtualResponse::forbidden(),
                };
                return match bytes_opt {
                    Some(png_bytes) => {
                        VirtualResponse::ok_preview_cacheable("image/png", png_bytes)
                    }
                    None => VirtualResponse::not_found(),
                };
            }
            return VirtualResponse::not_found();
        }
        if let Some((doc_token, page)) = crate::preview::parse_pdf_page_subpath(subpath) {
            let lookup = match registry.lock() {
                Ok(guard) => guard.lookup_pdf_page_or_source(doc_token, page),
                Err(_) => return VirtualResponse::forbidden(),
            };
            return match lookup {
                crate::preview::PdfPageLookup::Hit(png_bytes) => {
                    VirtualResponse::ok_preview_cacheable("image/png", png_bytes)
                }
                crate::preview::PdfPageLookup::Miss(backing) => {
                    let Some(png_bytes) =
                        crate::preview::render_pdf_page_from_backing(&backing, page)
                    else {
                        return VirtualResponse::not_found();
                    };
                    if let Ok(mut guard) = registry.lock() {
                        guard.cache_pdf_page(doc_token, page, png_bytes.clone());
                    }
                    VirtualResponse::ok_preview_cacheable("image/png", png_bytes)
                }
                crate::preview::PdfPageLookup::NotFound => VirtualResponse::not_found(),
            };
        }
        // On-demand resident file streaming (e.g., clipboard images `/res/cb-*`): look up the
        // validated path reference under the lock, then release the lock before bounded disk read.
        let resident_ref = match registry.lock() {
            Ok(guard) => {
                if guard.get(subpath).is_none() {
                    guard
                        .get_resident_file(subpath)
                        .or_else(|| {
                            subpath
                                .strip_prefix("preview/")
                                .and_then(|tok| guard.get_resident_file(tok))
                        })
                        .map(|(mime, path, max_bytes)| {
                            (mime.to_string(), path.to_path_buf(), max_bytes)
                        })
                } else {
                    None
                }
            }
            Err(_) => return VirtualResponse::forbidden(),
        };
        if let Some((mime, path, max_bytes)) = resident_ref {
            return serve_resident_file_response(&mime, &path, max_bytes, range_header);
        }
    }

    match registry.lock() {
        Ok(guard) => resolve_virtual_request_with_range(uri, range_header, &guard),
        Err(_) => VirtualResponse::forbidden(),
    }
}

/// Resolves a WebView2 request against `UI_ORIGIN` or `PREVIEW_ORIGIN`.
/// Any other origin (`https://example.com`, `http://`, `ws://`, `file://`, etc.)
/// is rejected with HTTP 403 and an empty response body.
pub fn resolve_virtual_request(uri: &str, registry: &PreviewResourceRegistry) -> VirtualResponse {
    resolve_virtual_request_with_range(uri, None, registry)
}

/// Resolves a WebView2 request with an optional HTTP `Range` header (`bytes=...`) so embedded
/// `<video>` / `<audio>` players receive `206 Partial Content` slices reliably.
pub fn resolve_virtual_request_with_range(
    uri: &str,
    range_header: Option<&str>,
    registry: &PreviewResourceRegistry,
) -> VirtualResponse {
    if !is_allowed_webview_url(uri) {
        return VirtualResponse::forbidden();
    }

    if let Some(subpath) = extract_origin_subpath(uri, UI_ORIGIN) {
        if has_invalid_subpath(subpath) {
            return VirtualResponse::forbidden();
        }
        let asset_path = if subpath.is_empty() {
            "index.html"
        } else {
            subpath
        };
        return match crate::ui::serve_ui_asset(asset_path) {
            Some((mime, bytes)) => {
                let csp = mime
                    .starts_with("text/html")
                    .then_some(crate::ui::ui_csp_header());
                VirtualResponse::ok(mime, bytes.to_vec(), csp)
            }
            None => VirtualResponse::not_found(),
        };
    }

    if let Some(subpath) = extract_origin_subpath(uri, PREVIEW_ORIGIN) {
        if subpath.is_empty() || has_invalid_subpath(subpath) {
            return VirtualResponse::not_found();
        }
        if let Some(icon_key) = subpath.strip_prefix("icon/") {
            if !icon_key.is_empty() && !icon_key.contains('/') {
                return match registry.get_icon(icon_key) {
                    Some(png_bytes) => {
                        VirtualResponse::ok_preview_cacheable("image/png", png_bytes.to_vec())
                    }
                    None => VirtualResponse::not_found(),
                };
            }
            return VirtualResponse::not_found();
        }
        let found = registry.get(subpath).or_else(|| {
            subpath
                .strip_prefix("preview/")
                .and_then(|token| registry.get(token))
        });
        return match found {
            Some((mime, bytes)) => {
                if let Some(hdr) = range_header
                    && let Some(parsed) = parse_single_byte_range(hdr, bytes.len())
                {
                    return match parsed {
                        ParsedByteRange::Satisfiable(start, end) => {
                            VirtualResponse::partial_preview(
                                mime,
                                bytes[start..=end].to_vec(),
                                start,
                                end,
                                bytes.len(),
                            )
                        }
                        ParsedByteRange::Unsatisfiable => {
                            VirtualResponse::range_not_satisfiable(bytes.len())
                        }
                    };
                }
                VirtualResponse::ok_preview(mime, bytes.to_vec())
            }
            None => VirtualResponse::not_found(),
        };
    }

    VirtualResponse::forbidden()
}

fn extract_origin_subpath<'a>(uri: &'a str, origin: &str) -> Option<&'a str> {
    let rest = uri.strip_prefix(origin)?;
    if !(rest.is_empty() || rest.starts_with('/') || rest.starts_with('?') || rest.starts_with('#'))
    {
        return None;
    }
    let path_only = rest.split(['?', '#']).next().unwrap_or("");
    Some(path_only.trim_start_matches('/'))
}

fn has_invalid_subpath(subpath: &str) -> bool {
    subpath.contains('\\')
        || subpath
            .split('/')
            .any(|segment| segment == ".." || segment == ".")
}

/// Resolves the WebView2 `DefaultBackgroundColor` `(A, R, G, B)` for a host window.
/// Transparent (`A = 0`) is used only when a live DWM backdrop succeeded; otherwise returns
/// opaque (`A = 255`) matching the active theme surface so DirectWrite ClearType stays active.
pub fn default_background_color_rgba(transparent: bool, dark_mode: bool) -> (u8, u8, u8, u8) {
    if transparent {
        (0, 0, 0, 0)
    } else if dark_mode {
        (255, 24, 24, 27) // --lumen-canvas dark (#18181b)
    } else {
        (255, 250, 248, 245) // --lumen-canvas light (#faf8f5)
    }
}

#[cfg(windows)]
fn apply_background_color(
    controller: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller,
    transparent: bool,
    dark_mode: bool,
) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_COLOR, ICoreWebView2Controller2,
    };
    use windows::core::Interface;

    if let Ok(controller2) = controller.cast::<ICoreWebView2Controller2>() {
        let (a, r, g, b) = default_background_color_rgba(transparent, dark_mode);
        let color = COREWEBVIEW2_COLOR {
            A: a,
            R: r,
            G: g,
            B: b,
        };
        let _ = unsafe { controller2.SetDefaultBackgroundColor(color) };
    }
}

/// Decodes an incoming `WebMessageAsJson` payload from WebView2 into `UiToHost`.
pub fn decode_ui_message(raw_json: &str) -> Result<UiToHost> {
    match serde_json::from_str::<UiToHost>(raw_json) {
        Ok(msg) => Ok(msg),
        Err(first_err) => {
            if let Ok(inner) = serde_json::from_str::<String>(raw_json)
                && let Ok(msg) = serde_json::from_str::<UiToHost>(&inner)
            {
                return Ok(msg);
            }
            Err(first_err.into())
        }
    }
}

#[cfg(any(windows, test))]
fn allows_agent_message(initial_url: &str, source: &str, msg: &UiToHost) -> bool {
    let source = source.split(['?', '#']).next().unwrap_or_default();
    if matches!(
        msg,
        UiToHost::AskAgentWithFiles { .. }
            | UiToHost::PromoteQaToAgent
            | UiToHost::OpenAgentWindow { .. }
    ) {
        initial_url == UI_ORIGIN && source.trim_end_matches('/') == UI_ORIGIN
    } else {
        initial_url == crate::agent_window::agent_url() && source == initial_url
    }
}

/// Returns the default WebView2 user-data directory (portable or per-user).
pub fn default_user_data_dir() -> PathBuf {
    crate::paths::webview_user_data_dir()
}

/// Queries the installed Evergreen WebView2 runtime version string on Windows.
pub fn available_runtime_version() -> Option<String> {
    #[cfg(windows)]
    {
        use webview2_com::Microsoft::Web::WebView2::Win32::GetAvailableCoreWebView2BrowserVersionString;
        use webview2_com::take_pwstr;
        use windows::core::{PCWSTR, PWSTR};

        let mut version = PWSTR::null();
        let hr =
            unsafe { GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut version) };
        if hr.is_err() || version.is_null() {
            return None;
        }
        let text = take_pwstr(version);
        if text.trim().is_empty() {
            None
        } else {
            Some(text)
        }
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Default Chromium browser flags passed to `CreateCoreWebView2EnvironmentWithOptions`
/// to disable unneeded background features, caches, and spare renderer bloat while keeping
/// hardware compositing, multi-process isolation, and normal timer throttling intact.
pub fn default_browser_arguments() -> &'static str {
    concat!(
        "--disable-background-networking ",
        "--disable-component-update ",
        "--disable-sync ",
        "--disable-default-apps ",
        "--disable-extensions ",
        "--disable-domain-reliability ",
        "--disable-speech-api ",
        "--metrics-recording-only ",
        "--no-default-browser-check ",
        "--no-first-run ",
        "--disk-cache-size=1048576 ",
        "--media-cache-size=1048576 ",
        "--renderer-process-limit=2 ",
        "--disable-features=SpareRendererForSitePerProcess,BackForwardCache,Translate,OptimizationHints,MediaRouter,DialMediaRouteProvider,AutofillServerCommunication,CertificateTransparencyComponentUpdater,InterestFeedContentSuggestions,Prerender2"
    )
}

/// Delay after hiding the launcher/aux windows before calling `TrySuspend` and releasing
/// hidden auxiliary controllers. Rapid re-wakes inside this window stay warm with 0ms resume cost.
pub const MAIN_IDLE_SUSPEND_DELAY_MS: u32 = 8_000;

/// Retry interval when `TrySuspend` returns a transient failure while hidden.
pub const SUSPEND_RETRY_DELAY_MS: u32 = 3_000;

/// Maximum bounded `TrySuspend` attempts before falling back to one-shot working-set trim.
pub const MAX_SUSPEND_RETRIES: u8 = 3;

/// Delay after background (`--background` / `--hidden`) launch before attempting idle prewarm.
pub const PREWARM_INITIAL_DELAY_MS: u32 = 10_000;

/// Retry interval when background prewarm is deferred because the user is actively interacting.
pub const PREWARM_RETRY_DELAY_MS: u32 = 5_000;

/// Minimum user input idle duration (`GetLastInputInfo`) required before background prewarm starts.
pub const PREWARM_USER_IDLE_MS: u32 = 2_000;

/// Maximum bounded prewarm scheduling attempts while waiting for user idle.
pub const PREWARM_MAX_ATTEMPTS: u8 = 3;

/// Single hot-residency grace window after a hidden prewarm completes without being shown.
/// After this window expires, the existing `IDLE_SUSPEND_TIMER_ID` suspend path takes over.
pub const PREWARM_HOT_RESIDENCY_MS: u32 = 60_000;

/// Fixed capacity for in-memory wake latency telemetry samples (zero PII, zero disk I/O).
pub const WAKE_TELEMETRY_CAPACITY: usize = 128;

/// How the WebView2 surface was prepared prior to a user wake request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WakeStartMode {
    Cold,
    Prewarmed,
    Warm,
    Resumed,
}

impl WakeStartMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cold => "cold",
            Self::Prewarmed => "prewarmed",
            Self::Warm => "warm",
            Self::Resumed => "resumed",
        }
    }
}

/// Which launcher entry mode was requested by the wake trigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WakeTriggerKind {
    Search,
    Clipboard,
}

impl WakeTriggerKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Search => "search",
            Self::Clipboard => "clipboard",
        }
    }
}

/// Background idle-prewarm lifecycle tracked inside [`WebViewIdleLifecycle`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrewarmStatus {
    NotStarted,
    Scheduled {
        attempt: u8,
    },
    InFlight {
        generation: u64,
        promoted: bool,
        wake_kind: WakeTriggerKind,
        is_prewarm: bool,
    },
    CompletedHidden,
    SkippedLowMemory,
    Failed,
    Cancelled,
}

/// Action returned when the one-shot background prewarm timer fires.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrewarmTimerAction {
    Start { generation: u64 },
    Reschedule { delay_ms: u32 },
    Cancel,
    Noop,
}

/// Action returned when a hotkey or tray wake requests the main launcher window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WakeInitAction {
    AlreadyReady,
    PromoteInFlight {
        generation: u64,
        wake_kind: WakeTriggerKind,
    },
    CancelPendingShow,
    StartForegroundAsync {
        generation: u64,
        cancel_prewarm_timer: bool,
    },
}

/// Action returned when staged async environment/controller creation settles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AsyncInitCompletion {
    Discard,
    PrewarmFailedSilent,
    HiddenReadyHotResidency {
        timer_ms: u32,
    },
    HiddenReadyLowMemory,
    ShowReady {
        wake_kind: WakeTriggerKind,
    },
    ShowFailed {
        wake_kind: WakeTriggerKind,
        allow_controlled_retry: bool,
    },
}

/// Side effects requested when Windows signals a low-memory resource notification.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LowMemoryPlan {
    pub cancel_prewarm_timer: bool,
    pub set_low_memory: bool,
    pub trigger_suspend_now: bool,
}

/// Snapshot of live window visibility and WebView2 residency across all Lumen desktop hosts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowsVisibilitySnapshot {
    pub main_visible: bool,
    pub main_exists: bool,
    pub settings_visible: bool,
    pub settings_has_webview: bool,
    pub floating_visible: bool,
    pub floating_has_webview: bool,
    pub agent_visible: bool,
    pub agent_has_webview: bool,
    pub agent_has_active_run: bool,
}

impl WindowsVisibilitySnapshot {
    pub fn any_visible(&self) -> bool {
        self.main_visible || self.settings_visible || self.floating_visible || self.agent_visible
    }
}

/// Side effects requested when waking the main launcher window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WakePlan {
    pub cancel_idle_timer: bool,
    pub resume_main: bool,
    pub restore_normal_memory: bool,
    pub had_dirty_state: bool,
}

/// Side effects requested when hiding the main launcher window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HidePlan {
    pub set_low_memory: bool,
    pub arm_idle_timer_ms: Option<u32>,
}

/// Side effects executed when the idle suspend/reclaim timer fires.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IdleTimerActions {
    pub release_settings_webview: bool,
    pub release_floating_webview: bool,
    pub release_agent_webview: bool,
    pub clear_preview_buffers: bool,
    pub try_suspend_main: bool,
    pub trim_webview_working_sets: bool,
}

/// Side effects executed after WebView2 reports the async `TrySuspend` result.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SuspendCompletionActions {
    pub resume_main_immediately: bool,
    pub trim_webview_working_sets: bool,
    pub rearm_timer_ms: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MainWebViewIdleState {
    Visible,
    HiddenWarm,
    Suspending { attempt: u8 },
    Suspended { working_set_trimmed: bool },
    SuspendExhausted { working_set_trimmed: bool },
}

/// Pure, cross-platform lifecycle state machine coordinating delayed main `TrySuspend`,
/// bounded retries, async hotkey-vs-suspend race recovery, hidden IPC suppression,
/// auxiliary WebView2 teardown, and one-shot working-set trimming.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebViewIdleLifecycle {
    state: MainWebViewIdleState,
    main_state_dirty: bool,
    aux_only_trimmed: bool,
    prewarm: PrewarmStatus,
    init_generation: u64,
    has_ever_shown: bool,
    prewarm_hot_residency: bool,
    main_dom_ready: bool,
    fg_retry_used: bool,
}

impl Default for WebViewIdleLifecycle {
    fn default() -> Self {
        Self::new()
    }
}

impl WebViewIdleLifecycle {
    pub const fn new() -> Self {
        Self {
            state: MainWebViewIdleState::HiddenWarm,
            main_state_dirty: false,
            aux_only_trimmed: false,
            prewarm: PrewarmStatus::NotStarted,
            init_generation: 0,
            has_ever_shown: false,
            prewarm_hot_residency: false,
            main_dom_ready: false,
            fg_retry_used: false,
        }
    }

    pub const fn state(&self) -> MainWebViewIdleState {
        self.state
    }

    pub const fn is_main_dirty(&self) -> bool {
        self.main_state_dirty
    }

    pub const fn prewarm_status(&self) -> PrewarmStatus {
        self.prewarm
    }

    pub const fn is_main_dom_ready(&self) -> bool {
        self.main_dom_ready
    }

    pub const fn prewarm_hot_residency_active(&self) -> bool {
        self.prewarm_hot_residency
    }

    pub const fn has_promoted_init(&self) -> bool {
        matches!(self.prewarm, PrewarmStatus::InFlight { promoted: true, .. })
    }

    pub const fn matches_inflight_generation(&self, generation: u64) -> bool {
        matches!(
            self.prewarm,
            PrewarmStatus::InFlight { generation: cur, .. } if cur == generation
        )
    }

    pub fn on_main_dom_ready(&mut self) {
        self.main_dom_ready = true;
    }

    fn next_init_generation(&mut self) -> u64 {
        self.init_generation = self.init_generation.wrapping_add(1).max(1);
        self.init_generation
    }

    /// Schedules a single delayed idle prewarm strictly for background (`--hidden` / `--background`)
    /// launches when no window is visible and the system is not under low-memory pressure.
    pub fn schedule_prewarm(
        &mut self,
        start_hidden: bool,
        snap: WindowsVisibilitySnapshot,
        low_memory: bool,
    ) -> Option<u32> {
        if !start_hidden || snap.main_exists || snap.any_visible() {
            return None;
        }
        if low_memory {
            self.prewarm = PrewarmStatus::SkippedLowMemory;
            return None;
        }
        if self.prewarm != PrewarmStatus::NotStarted {
            return None;
        }
        self.prewarm = PrewarmStatus::Scheduled { attempt: 1 };
        Some(PREWARM_INITIAL_DELAY_MS)
    }

    /// Evaluates the one-shot prewarm timer against user idle duration, visibility, low memory,
    /// and shutdown state. Never initiates synchronous WebView2 creation.
    pub fn on_prewarm_timer(
        &mut self,
        snap: WindowsVisibilitySnapshot,
        user_idle_ms: u32,
        low_memory: bool,
        shutting_down: bool,
    ) -> PrewarmTimerAction {
        if shutting_down {
            if matches!(
                self.prewarm,
                PrewarmStatus::Scheduled { .. } | PrewarmStatus::InFlight { .. }
            ) {
                self.prewarm = PrewarmStatus::Cancelled;
            }
            return PrewarmTimerAction::Cancel;
        }
        let PrewarmStatus::Scheduled { attempt } = self.prewarm else {
            return PrewarmTimerAction::Noop;
        };
        if snap.main_exists || snap.any_visible() {
            self.prewarm = PrewarmStatus::Cancelled;
            return PrewarmTimerAction::Cancel;
        }
        if low_memory {
            self.prewarm = PrewarmStatus::SkippedLowMemory;
            return PrewarmTimerAction::Cancel;
        }
        if user_idle_ms < PREWARM_USER_IDLE_MS {
            if attempt < PREWARM_MAX_ATTEMPTS {
                self.prewarm = PrewarmStatus::Scheduled {
                    attempt: attempt.saturating_add(1),
                };
                return PrewarmTimerAction::Reschedule {
                    delay_ms: PREWARM_RETRY_DELAY_MS,
                };
            }
            self.prewarm = PrewarmStatus::Cancelled;
            return PrewarmTimerAction::Cancel;
        }
        let generation = self.next_init_generation();
        self.prewarm = PrewarmStatus::InFlight {
            generation,
            promoted: false,
            wake_kind: WakeTriggerKind::Search,
            is_prewarm: true,
        };
        PrewarmTimerAction::Start { generation }
    }

    /// Coordinates a user wake request against any scheduled or in-flight async initialization.
    /// Reuses an in-flight prewarm (promoting it to foreground), cancels pending show on duplicate
    /// same-kind hotkey presses, and never permits duplicate controller creation.
    pub fn on_wake_requested(
        &mut self,
        main_exists: bool,
        wake_kind: WakeTriggerKind,
    ) -> WakeInitAction {
        if main_exists {
            return WakeInitAction::AlreadyReady;
        }
        match self.prewarm {
            PrewarmStatus::InFlight {
                generation,
                promoted,
                wake_kind: current_kind,
                is_prewarm,
            } => {
                if promoted && current_kind == wake_kind {
                    self.prewarm = PrewarmStatus::InFlight {
                        generation,
                        promoted: false,
                        wake_kind: current_kind,
                        is_prewarm,
                    };
                    WakeInitAction::CancelPendingShow
                } else {
                    self.prewarm = PrewarmStatus::InFlight {
                        generation,
                        promoted: true,
                        wake_kind,
                        is_prewarm,
                    };
                    WakeInitAction::PromoteInFlight {
                        generation,
                        wake_kind,
                    }
                }
            }
            PrewarmStatus::Scheduled { .. } => {
                let generation = self.next_init_generation();
                self.fg_retry_used = true;
                self.prewarm = PrewarmStatus::InFlight {
                    generation,
                    promoted: true,
                    wake_kind,
                    is_prewarm: false,
                };
                WakeInitAction::StartForegroundAsync {
                    generation,
                    cancel_prewarm_timer: true,
                }
            }
            PrewarmStatus::NotStarted
            | PrewarmStatus::CompletedHidden
            | PrewarmStatus::SkippedLowMemory
            | PrewarmStatus::Failed
            | PrewarmStatus::Cancelled => {
                let generation = self.next_init_generation();
                self.fg_retry_used = true;
                self.prewarm = PrewarmStatus::InFlight {
                    generation,
                    promoted: true,
                    wake_kind,
                    is_prewarm: false,
                };
                WakeInitAction::StartForegroundAsync {
                    generation,
                    cancel_prewarm_timer: false,
                }
            }
        }
    }

    /// Handles completion of staged async environment/controller creation, discarding stale
    /// generations or callbacks arriving after shutdown.
    pub fn on_async_init_finished(
        &mut self,
        generation: u64,
        succeeded: bool,
        shutting_down: bool,
        low_memory: bool,
    ) -> AsyncInitCompletion {
        if shutting_down {
            self.prewarm = PrewarmStatus::Cancelled;
            return AsyncInitCompletion::Discard;
        }
        let PrewarmStatus::InFlight {
            generation: cur_gen,
            promoted,
            wake_kind,
            is_prewarm,
        } = self.prewarm
        else {
            return AsyncInitCompletion::Discard;
        };
        if cur_gen != generation {
            return AsyncInitCompletion::Discard;
        }
        if !succeeded {
            self.prewarm = PrewarmStatus::Failed;
            self.main_dom_ready = false;
            if !promoted {
                self.fg_retry_used = false;
                return AsyncInitCompletion::PrewarmFailedSilent;
            }
            let allow_controlled_retry = is_prewarm && !self.fg_retry_used;
            if allow_controlled_retry {
                self.fg_retry_used = true;
            }
            return AsyncInitCompletion::ShowFailed {
                wake_kind,
                allow_controlled_retry,
            };
        }

        self.fg_retry_used = false;
        self.prewarm = PrewarmStatus::CompletedHidden;
        if promoted {
            self.prewarm_hot_residency = false;
            return AsyncInitCompletion::ShowReady { wake_kind };
        }
        self.main_state_dirty = true;
        if low_memory {
            self.prewarm_hot_residency = false;
            AsyncInitCompletion::HiddenReadyLowMemory
        } else {
            self.prewarm_hot_residency = true;
            AsyncInitCompletion::HiddenReadyHotResidency {
                timer_ms: PREWARM_HOT_RESIDENCY_MS,
            }
        }
    }

    /// Reacts to a Windows low-memory notification by skipping unstarted prewarm and nudging
    /// hidden instances directly into the existing low-memory + `TrySuspend` path.
    pub fn on_low_memory(&mut self, snap: WindowsVisibilitySnapshot) -> LowMemoryPlan {
        let mut cancel_prewarm_timer = false;
        if matches!(self.prewarm, PrewarmStatus::Scheduled { .. }) {
            self.prewarm = PrewarmStatus::SkippedLowMemory;
            cancel_prewarm_timer = true;
        }
        if !snap.main_visible && snap.main_exists {
            self.prewarm_hot_residency = false;
            let trigger_suspend_now = matches!(self.state, MainWebViewIdleState::HiddenWarm);
            let set_low_memory = !matches!(self.state, MainWebViewIdleState::Suspended { .. });
            LowMemoryPlan {
                cancel_prewarm_timer,
                set_low_memory,
                trigger_suspend_now,
            }
        } else {
            LowMemoryPlan {
                cancel_prewarm_timer,
                set_low_memory: false,
                trigger_suspend_now: false,
            }
        }
    }

    /// Classifies how the main WebView2 surface is entering this wake before transitioning to `Visible`.
    pub const fn classify_wake_start(&self, main_exists: bool) -> WakeStartMode {
        if !main_exists {
            if matches!(
                self.prewarm,
                PrewarmStatus::InFlight {
                    is_prewarm: true,
                    ..
                }
            ) {
                WakeStartMode::Prewarmed
            } else {
                WakeStartMode::Cold
            }
        } else if matches!(
            self.state,
            MainWebViewIdleState::Suspending { .. }
                | MainWebViewIdleState::Suspended { .. }
                | MainWebViewIdleState::SuspendExhausted { .. }
        ) {
            WakeStartMode::Resumed
        } else if !self.has_ever_shown && matches!(self.prewarm, PrewarmStatus::CompletedHidden) {
            WakeStartMode::Prewarmed
        } else {
            WakeStartMode::Warm
        }
    }

    /// Marks the lifecycle as shutting down so late async callbacks are discarded cleanly.
    pub fn on_shutdown(&mut self) {
        self.prewarm = PrewarmStatus::Cancelled;
        self.prewarm_hot_residency = false;
        self.main_dom_ready = false;
    }

    pub fn on_main_shown(&mut self) -> WakePlan {
        let prev = self.state;
        let had_dirty_state = self.main_state_dirty;
        self.state = MainWebViewIdleState::Visible;
        self.main_state_dirty = false;
        self.aux_only_trimmed = false;
        self.has_ever_shown = true;
        self.prewarm_hot_residency = false;
        WakePlan {
            cancel_idle_timer: true,
            resume_main: matches!(
                prev,
                MainWebViewIdleState::Suspending { .. } | MainWebViewIdleState::Suspended { .. }
            ),
            restore_normal_memory: prev != MainWebViewIdleState::Visible,
            had_dirty_state,
        }
    }

    pub fn on_main_hidden(&mut self) -> HidePlan {
        self.prewarm_hot_residency = false;
        match self.state {
            MainWebViewIdleState::Suspended { .. }
            | MainWebViewIdleState::SuspendExhausted { .. } => HidePlan {
                set_low_memory: false,
                arm_idle_timer_ms: None,
            },
            MainWebViewIdleState::Visible
            | MainWebViewIdleState::HiddenWarm
            | MainWebViewIdleState::Suspending { .. } => {
                self.state = MainWebViewIdleState::HiddenWarm;
                HidePlan {
                    set_low_memory: true,
                    arm_idle_timer_ms: Some(MAIN_IDLE_SUSPEND_DELAY_MS),
                }
            }
        }
    }

    pub fn on_aux_window_shown(&mut self) {
        self.aux_only_trimmed = false;
        match &mut self.state {
            MainWebViewIdleState::Suspended {
                working_set_trimmed,
            }
            | MainWebViewIdleState::SuspendExhausted {
                working_set_trimmed,
            } => {
                *working_set_trimmed = false;
            }
            MainWebViewIdleState::Visible
            | MainWebViewIdleState::HiddenWarm
            | MainWebViewIdleState::Suspending { .. } => {}
        }
    }

    pub fn on_aux_window_hidden(&mut self, any_aux_has_webview: bool) -> Option<u32> {
        self.aux_only_trimmed = false;
        match &mut self.state {
            MainWebViewIdleState::Suspended {
                working_set_trimmed,
            }
            | MainWebViewIdleState::SuspendExhausted {
                working_set_trimmed,
            } => {
                *working_set_trimmed = false;
            }
            MainWebViewIdleState::Visible
            | MainWebViewIdleState::HiddenWarm
            | MainWebViewIdleState::Suspending { .. } => {}
        }
        (any_aux_has_webview || self.state != MainWebViewIdleState::Visible)
            .then_some(MAIN_IDLE_SUSPEND_DELAY_MS)
    }

    /// Returns `true` only while the main panel is visible; otherwise records dirty state
    /// so background IPC never auto-resumes a hidden or suspended WebView2 renderer.
    pub fn can_deliver_main_ipc(&mut self) -> bool {
        if self.state == MainWebViewIdleState::Visible {
            true
        } else {
            self.main_state_dirty = true;
            false
        }
    }

    pub fn on_idle_timer(&mut self, snap: WindowsVisibilitySnapshot) -> IdleTimerActions {
        let mut actions = IdleTimerActions {
            release_settings_webview: !snap.settings_visible && snap.settings_has_webview,
            release_floating_webview: !snap.floating_visible && snap.floating_has_webview,
            release_agent_webview: !snap.agent_visible
                && snap.agent_has_webview
                && !snap.agent_has_active_run,
            clear_preview_buffers: !snap.main_visible && !snap.floating_visible,
            try_suspend_main: false,
            trim_webview_working_sets: false,
        };

        if !snap.main_visible && snap.main_exists {
            match &mut self.state {
                MainWebViewIdleState::HiddenWarm => {
                    self.state = MainWebViewIdleState::Suspending { attempt: 1 };
                    actions.try_suspend_main = true;
                }
                MainWebViewIdleState::Suspending { attempt } => {
                    *attempt = attempt.saturating_add(1);
                    actions.try_suspend_main = true;
                }
                MainWebViewIdleState::Suspended {
                    working_set_trimmed,
                }
                | MainWebViewIdleState::SuspendExhausted {
                    working_set_trimmed,
                } => {
                    if !*working_set_trimmed && !snap.any_visible() && !snap.agent_has_active_run {
                        *working_set_trimmed = true;
                        actions.trim_webview_working_sets = true;
                    }
                }
                MainWebViewIdleState::Visible => {}
            }
        } else if !snap.main_exists
            && !snap.any_visible()
            && !snap.agent_has_active_run
            && !self.aux_only_trimmed
        {
            self.aux_only_trimmed = true;
            actions.trim_webview_working_sets = true;
        }

        actions
    }

    pub fn on_try_suspend_completed(
        &mut self,
        succeeded: bool,
        snap: WindowsVisibilitySnapshot,
    ) -> SuspendCompletionActions {
        if self.state == MainWebViewIdleState::Visible {
            return SuspendCompletionActions {
                resume_main_immediately: succeeded,
                trim_webview_working_sets: false,
                rearm_timer_ms: None,
            };
        }

        if let MainWebViewIdleState::Suspending { attempt } = self.state
            && !snap.main_visible
        {
            if succeeded {
                let should_trim = !snap.any_visible() && !snap.agent_has_active_run;
                self.state = MainWebViewIdleState::Suspended {
                    working_set_trimmed: should_trim,
                };
                return SuspendCompletionActions {
                    resume_main_immediately: false,
                    trim_webview_working_sets: should_trim,
                    rearm_timer_ms: None,
                };
            }
            if attempt < MAX_SUSPEND_RETRIES {
                return SuspendCompletionActions {
                    resume_main_immediately: false,
                    trim_webview_working_sets: false,
                    rearm_timer_ms: Some(SUSPEND_RETRY_DELAY_MS),
                };
            }
            let should_trim = !snap.any_visible() && !snap.agent_has_active_run;
            self.state = MainWebViewIdleState::SuspendExhausted {
                working_set_trimmed: should_trim,
            };
            return SuspendCompletionActions {
                resume_main_immediately: false,
                trim_webview_working_sets: should_trim,
                rearm_timer_ms: None,
            };
        }

        SuspendCompletionActions::default()
    }
}

/// Completed five-stage wake timing sample containing strictly numeric durations and enums.
/// Host stages (`hwnd_visible_us`, `host_state_us`, `host_receipt_us`) are measured solely in
/// Rust `std::time::Instant`; UI stages (`js_input_ready_us`, `js_first_results_us`,
/// `js_first_frame_proxy_us`) are measured solely in JS `performance.now()`. The two clock
/// domains are never subtracted from each other.
///
/// Zero PII: query strings, file paths, and clipboard payloads cannot be represented here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WakeSample {
    pub wake_id: u64,
    pub mode: WakeStartMode,
    pub kind: WakeTriggerKind,
    /// T0 (hotkey/wake request) -> T1 (HWND visible via `ShowWindow`), Rust `Instant` domain.
    pub hwnd_visible_us: Option<u32>,
    /// T0 -> initial wake `StateUpdate` handed to WebView2 IPC, Rust `Instant` domain.
    pub host_state_us: Option<u32>,
    /// T0 -> async `wake_metric` receipt processed by host, Rust `Instant` domain.
    pub host_receipt_us: Option<u32>,
    /// UI receipt -> T2 (search input focused and ready), JS `performance.now()` domain.
    pub js_input_ready_us: Option<u32>,
    /// UI receipt -> T3 (initial wake results rendered to DOM), JS `performance.now()` domain.
    pub js_first_results_us: Option<u32>,
    /// UI receipt -> T4 (double-`requestAnimationFrame` paint proxy), JS `performance.now()` domain.
    pub js_first_frame_proxy_us: Option<u32>,
    /// Number of rendered rows (never their content).
    pub result_count: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StagePercentiles {
    pub count: usize,
    pub p50_us: u32,
    pub p95_us: u32,
    pub p99_us: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WakeStatsSummary {
    pub total_samples: usize,
    pub hwnd_visible: StagePercentiles,
    pub host_state: StagePercentiles,
    pub host_receipt: StagePercentiles,
    pub js_input_ready: StagePercentiles,
    pub js_first_results: StagePercentiles,
    pub js_first_frame_proxy: StagePercentiles,
}

struct PendingWake {
    wake_id: u64,
    mode: WakeStartMode,
    kind: WakeTriggerKind,
    t0: std::time::Instant,
    hwnd_visible_us: Option<u32>,
    host_state_us: Option<u32>,
}

fn duration_to_u32_us(d: std::time::Duration) -> u32 {
    d.as_micros().min(u32::MAX as u128) as u32
}

fn compute_percentiles(mut values: Vec<u32>) -> StagePercentiles {
    if values.is_empty() {
        return StagePercentiles::default();
    }
    values.sort_unstable();
    let n = values.len();
    let pick = |num: usize, den: usize| -> u32 {
        let idx = (n * num).div_ceil(den).saturating_sub(1).min(n - 1);
        values[idx]
    };
    StagePercentiles {
        count: n,
        p50_us: pick(50, 100),
        p95_us: pick(95, 100),
        p99_us: pick(99, 100),
    }
}

/// Fixed-capacity ring buffer aggregating wake telemetry across `cold / prewarmed / warm / resumed`
/// and `search / clipboard` without allocating unbounded history or performing disk/network I/O.
pub struct WakeTelemetry {
    next_id: u64,
    pending: Option<PendingWake>,
    samples: std::collections::VecDeque<WakeSample>,
    capacity: usize,
}

impl Default for WakeTelemetry {
    fn default() -> Self {
        Self::new()
    }
}

impl WakeTelemetry {
    pub fn new() -> Self {
        Self::with_capacity(WAKE_TELEMETRY_CAPACITY)
    }

    pub fn with_capacity(capacity: usize) -> Self {
        let cap = capacity.max(1);
        Self {
            next_id: 0,
            pending: None,
            samples: std::collections::VecDeque::with_capacity(cap),
            capacity: cap,
        }
    }

    pub fn begin_wake(
        &mut self,
        mode: WakeStartMode,
        kind: WakeTriggerKind,
        t0: std::time::Instant,
    ) -> u64 {
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let wake_id = self.next_id;
        self.pending = Some(PendingWake {
            wake_id,
            mode,
            kind,
            t0,
            hwnd_visible_us: None,
            host_state_us: None,
        });
        wake_id
    }

    pub fn record_hwnd_visible(&mut self, wake_id: u64, t1: std::time::Instant) {
        if let Some(pending) = self.pending.as_mut()
            && pending.wake_id == wake_id
        {
            pending.hwnd_visible_us =
                Some(duration_to_u32_us(t1.saturating_duration_since(pending.t0)));
        }
    }

    pub fn record_host_state_sent(&mut self, wake_id: u64, t_sent: std::time::Instant) {
        if let Some(pending) = self.pending.as_mut()
            && pending.wake_id == wake_id
        {
            pending.host_state_us = Some(duration_to_u32_us(
                t_sent.saturating_duration_since(pending.t0),
            ));
        }
    }

    pub fn cancel_pending(&mut self, wake_id: Option<u64>) {
        if let Some(target) = wake_id {
            if self.pending.as_ref().is_some_and(|p| p.wake_id == target) {
                self.pending = None;
            }
        } else {
            self.pending = None;
        }
    }

    /// Commits an async UI `wake_metric` receipt matching the active `wake_id`.
    /// Stale, duplicate, or unknown `wake_id` receipts are silently ignored.
    pub fn record_ui_receipt(
        &mut self,
        wake_id: u64,
        t_receipt: std::time::Instant,
        js_input_ready_us: Option<u32>,
        js_first_results_us: Option<u32>,
        js_first_frame_proxy_us: Option<u32>,
        result_count: usize,
    ) -> bool {
        let Some(pending) = self.pending.as_ref() else {
            return false;
        };
        if pending.wake_id != wake_id {
            return false;
        }
        let pending = self.pending.take().unwrap();
        let host_receipt_us = Some(duration_to_u32_us(
            t_receipt.saturating_duration_since(pending.t0),
        ));
        if self.samples.len() == self.capacity {
            self.samples.pop_front();
        }
        self.samples.push_back(WakeSample {
            wake_id: pending.wake_id,
            mode: pending.mode,
            kind: pending.kind,
            hwnd_visible_us: pending.hwnd_visible_us,
            host_state_us: pending.host_state_us,
            host_receipt_us,
            js_input_ready_us,
            js_first_results_us,
            js_first_frame_proxy_us,
            result_count,
        });
        true
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    pub fn samples(&self) -> &std::collections::VecDeque<WakeSample> {
        &self.samples
    }

    pub fn summary(
        &self,
        filter_mode: Option<WakeStartMode>,
        filter_kind: Option<WakeTriggerKind>,
    ) -> WakeStatsSummary {
        let mut total = 0usize;
        let mut hwnd_visible = Vec::new();
        let mut host_state = Vec::new();
        let mut host_receipt = Vec::new();
        let mut js_input_ready = Vec::new();
        let mut js_first_results = Vec::new();
        let mut js_first_frame_proxy = Vec::new();

        for s in &self.samples {
            if let Some(m) = filter_mode
                && s.mode != m
            {
                continue;
            }
            if let Some(k) = filter_kind
                && s.kind != k
            {
                continue;
            }
            total += 1;
            if let Some(v) = s.hwnd_visible_us {
                hwnd_visible.push(v);
            }
            if let Some(v) = s.host_state_us {
                host_state.push(v);
            }
            if let Some(v) = s.host_receipt_us {
                host_receipt.push(v);
            }
            if let Some(v) = s.js_input_ready_us {
                js_input_ready.push(v);
            }
            if let Some(v) = s.js_first_results_us {
                js_first_results.push(v);
            }
            if let Some(v) = s.js_first_frame_proxy_us {
                js_first_frame_proxy.push(v);
            }
        }

        WakeStatsSummary {
            total_samples: total,
            hwnd_visible: compute_percentiles(hwnd_visible),
            host_state: compute_percentiles(host_state),
            host_receipt: compute_percentiles(host_receipt),
            js_input_ready: compute_percentiles(js_input_ready),
            js_first_results: compute_percentiles(js_first_results),
            js_first_frame_proxy: compute_percentiles(js_first_frame_proxy),
        }
    }
}

#[cfg(windows)]
fn build_environment_options()
-> webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2EnvironmentOptions {
    use webview2_com::CoreWebView2EnvironmentOptions;
    let opts = CoreWebView2EnvironmentOptions::default();
    unsafe {
        opts.set_additional_browser_arguments(default_browser_arguments().to_string());
        opts.set_allow_single_sign_on_using_os_primary_account(false);
        opts.set_exclusive_user_data_folder_access(true);
        opts.set_is_custom_crash_reporting_enabled(true);
        opts.set_enable_tracking_prevention(false);
        opts.set_are_browser_extensions_enabled(false);
    }
    opts.into()
}

/// Verifies WebView2 runtime availability and environment creation without opening UI.
pub fn probe_environment(user_data_dir: &Path) -> Result<String> {
    #[cfg(windows)]
    {
        use std::cell::RefCell;
        use std::rc::Rc;
        use webview2_com::CreateCoreWebView2EnvironmentCompletedHandler;
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2Environment,
        };
        use windows::core::{HSTRING, PCWSTR};

        let version = available_runtime_version()
            .ok_or_else(|| anyhow::anyhow!("Microsoft Edge WebView2 runtime not found"))?;
        std::fs::create_dir_all(user_data_dir)?;

        let user_data_wide = HSTRING::from(user_data_dir.as_os_str());
        let env_options = build_environment_options();
        let env_slot: Rc<RefCell<Option<ICoreWebView2Environment>>> = Rc::new(RefCell::new(None));
        let env_slot_cb = Rc::clone(&env_slot);

        CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
            Box::new(move |handler| unsafe {
                CreateCoreWebView2EnvironmentWithOptions(
                    PCWSTR::null(),
                    &user_data_wide,
                    Some(&env_options),
                    &handler,
                )
                .map_err(webview2_com::Error::WindowsError)
            }),
            Box::new(move |result, environment| {
                result?;
                *env_slot_cb.borrow_mut() = environment;
                Ok(())
            }),
        )
        .map_err(|err| anyhow::anyhow!("CreateCoreWebView2EnvironmentWithOptions failed: {err}"))?;

        if env_slot.borrow().is_none() {
            anyhow::bail!("WebView2 environment callback returned null environment");
        }
        Ok(version)
    }
    #[cfg(not(windows))]
    {
        let _ = user_data_dir;
        anyhow::bail!("WebView2 runtime probe is only available on Windows")
    }
}

/// Cached `ICoreWebView2Environment` shared across Launcher, Floating Preview, Settings, and Agent
/// windows so WebView2 spawns a single browser process group and avoids redundant cold starts.
#[cfg(windows)]
#[derive(Clone)]
pub struct SharedWebViewEnvironment(
    webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment,
);

#[cfg(windows)]
impl SharedWebViewEnvironment {
    /// Creates a shared `ICoreWebView2Environment` rooted at `user_data_dir`.
    pub fn create(user_data_dir: &Path) -> Result<Self> {
        use std::cell::RefCell;
        use std::rc::Rc;
        use webview2_com::CreateCoreWebView2EnvironmentCompletedHandler;
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2Environment,
        };
        use windows::core::{HSTRING, PCWSTR};

        std::fs::create_dir_all(user_data_dir)?;
        let user_data_wide = HSTRING::from(user_data_dir.as_os_str());
        let env_options = build_environment_options();
        let env_slot: Rc<RefCell<Option<ICoreWebView2Environment>>> = Rc::new(RefCell::new(None));
        let env_slot_cb = Rc::clone(&env_slot);

        CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
            Box::new(move |handler| unsafe {
                CreateCoreWebView2EnvironmentWithOptions(
                    PCWSTR::null(),
                    &user_data_wide,
                    Some(&env_options),
                    &handler,
                )
                .map_err(webview2_com::Error::WindowsError)
            }),
            Box::new(move |result, environment| {
                result?;
                *env_slot_cb.borrow_mut() = environment;
                Ok(())
            }),
        )
        .map_err(|err| anyhow::anyhow!("WebView2 environment creation failed: {err}"))?;

        let env = env_slot
            .borrow_mut()
            .take()
            .ok_or_else(|| anyhow::anyhow!("WebView2 environment unavailable"))?;
        Ok(Self(env))
    }

    /// Creates a shared `ICoreWebView2Environment` asynchronously on the current UI STA thread
    /// without blocking or spinning a nested modal message loop.
    pub fn create_async<F: FnOnce(Result<Self>) + 'static>(user_data_dir: &Path, on_complete: F) {
        use std::cell::RefCell;
        use std::rc::Rc;
        use webview2_com::CreateCoreWebView2EnvironmentCompletedHandler;
        use webview2_com::Microsoft::Web::WebView2::Win32::CreateCoreWebView2EnvironmentWithOptions;
        use windows::core::{HSTRING, PCWSTR};

        if let Err(err) = std::fs::create_dir_all(user_data_dir) {
            on_complete(Err(err.into()));
            return;
        }
        let user_data_wide = HSTRING::from(user_data_dir.as_os_str());
        let env_options = build_environment_options();
        let callback = Rc::new(RefCell::new(Some(on_complete)));
        let cb_for_handler = Rc::clone(&callback);
        let handler =
            CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |result, env| {
                if let Some(cb) = cb_for_handler.borrow_mut().take() {
                    match (result, env) {
                        (Ok(()), Some(environment)) => cb(Ok(Self(environment))),
                        (Err(err), _) => {
                            cb(Err(anyhow::anyhow!(
                                "WebView2 environment creation failed: {err}"
                            )));
                        }
                        (Ok(()), None) => {
                            cb(Err(anyhow::anyhow!("WebView2 environment unavailable")));
                        }
                    }
                }
                Ok(())
            }));

        if let Err(err) = unsafe {
            CreateCoreWebView2EnvironmentWithOptions(
                PCWSTR::null(),
                &user_data_wide,
                Some(&env_options),
                &handler,
            )
        } && let Some(cb) = callback.borrow_mut().take()
        {
            cb(Err(anyhow::anyhow!(
                "CreateCoreWebView2EnvironmentWithOptions failed: {err}"
            )));
        }
    }

    /// Requests the OS to trim idle working-set pages across every WebView2 child process
    /// owned by this environment once all windows are hidden and suspended.
    pub fn trim_process_working_sets(&self) -> usize {
        use std::collections::HashSet;
        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment8;
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Memory::{
            SETPROCESSWORKINGSETSIZEEX_FLAGS, SetProcessWorkingSetSizeEx,
        };
        use windows::Win32::System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA,
        };
        use windows::core::Interface;

        let Ok(env8) = self.0.cast::<ICoreWebView2Environment8>() else {
            return 0;
        };
        let Ok(infos) = (unsafe { env8.GetProcessInfos() }) else {
            return 0;
        };
        let mut count = 0u32;
        if unsafe { infos.Count(&mut count) }.is_err() {
            return 0;
        }
        let self_pid = std::process::id();
        let mut seen = HashSet::new();
        let mut trimmed = 0usize;
        for idx in 0..count {
            let Ok(info) = (unsafe { infos.GetValueAtIndex(idx) }) else {
                continue;
            };
            let mut raw_pid = 0i32;
            if unsafe { info.ProcessId(&mut raw_pid) }.is_err() || raw_pid <= 0 {
                continue;
            }
            let pid = raw_pid as u32;
            if pid == self_pid || !seen.insert(pid) {
                continue;
            }
            if let Ok(handle) = unsafe {
                OpenProcess(
                    PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION,
                    false,
                    pid,
                )
            } {
                if unsafe {
                    SetProcessWorkingSetSizeEx(
                        handle,
                        usize::MAX,
                        usize::MAX,
                        SETPROCESSWORKINGSETSIZEEX_FLAGS(0),
                    )
                }
                .is_ok()
                {
                    trimmed += 1;
                }
                unsafe {
                    let _ = CloseHandle(handle);
                }
            }
        }
        trimmed
    }
}

#[cfg(windows)]
mod pdf_deferral {
    use super::{PLAIN_NO_STORE_HEADERS, preview_cacheable_headers};
    use std::cell::RefCell;
    use std::collections::{HashMap, VecDeque};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex, OnceLock};
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2Deferral, ICoreWebView2Environment, ICoreWebView2WebResourceRequestedEventArgs,
    };
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::Com::STREAM_SEEK_SET;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::SHCreateMemStream;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_MESSAGE, PostMessageW,
        RegisterClassExW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WNDCLASSEXW,
    };
    use windows::core::{HSTRING, PCWSTR};

    const SINK_CLASS_NAME: &str = "LumenWebViewPdfDeferralSink";
    pub(super) const WM_PDF_DEFERRAL_READY: u32 = WM_APP + 0x41;

    static SINK_CLASS_REGISTERED: OnceLock<()> = OnceLock::new();
    static NEXT_JOB_ID: AtomicU64 = AtomicU64::new(1);

    type CompletedPdfQueue = Arc<Mutex<VecDeque<(u64, Option<Vec<u8>>)>>>;

    pub(super) struct PendingPdfDeferral {
        pub(super) args: ICoreWebView2WebResourceRequestedEventArgs,
        pub(super) deferral: ICoreWebView2Deferral,
        pub(super) env: ICoreWebView2Environment,
    }

    struct ThreadDispatcher {
        sink_hwnd_raw: isize,
        pending: HashMap<u64, PendingPdfDeferral>,
        completed: CompletedPdfQueue,
    }

    thread_local! {
        static DISPATCHER: RefCell<Option<ThreadDispatcher>> = const { RefCell::new(None) };
    }

    pub(super) fn respond_with_slice(
        env: &ICoreWebView2Environment,
        args: &ICoreWebView2WebResourceRequestedEventArgs,
        status: u16,
        reason: &str,
        headers: &str,
        body_opt: Option<&[u8]>,
    ) -> windows::core::Result<()> {
        let stream = unsafe { SHCreateMemStream(body_opt) };
        if let Some(ref mem_stream) = stream {
            unsafe {
                let _ = mem_stream.Seek(0, STREAM_SEEK_SET, None);
            }
        }
        let reason_h = HSTRING::from(reason);
        let headers_h = HSTRING::from(headers);
        let web_resp = unsafe {
            env.CreateWebResourceResponse(stream.as_ref(), status as i32, &reason_h, &headers_h)?
        };
        unsafe { args.SetResponse(&web_resp)? };
        Ok(())
    }

    fn ensure_sink_window() -> Option<isize> {
        let hinst_mod = unsafe { GetModuleHandleW(None) }.ok()?;
        let hinst: HINSTANCE = hinst_mod.into();
        let class_h = HSTRING::from(SINK_CLASS_NAME);
        SINK_CLASS_REGISTERED.get_or_init(|| {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(sink_wnd_proc),
                hInstance: hinst,
                lpszClassName: PCWSTR(class_h.as_ptr()),
                ..Default::default()
            };
            unsafe {
                let _ = RegisterClassExW(&wc);
            }
        });
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                PCWSTR(class_h.as_ptr()),
                PCWSTR::null(),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(hinst),
                None,
            )
        }
        .ok()?;
        Some(hwnd.0 as isize)
    }

    /// Registers an STA-affine WebView2 deferral on the current UI thread and returns
    /// `(job_id, sink_hwnd_raw, completed_queue)` so the background MTA worker can post
    /// completion back to the UI STA thread safely.
    pub(super) fn register_pending(
        pending: PendingPdfDeferral,
    ) -> Option<(u64, isize, CompletedPdfQueue)> {
        let job_id = NEXT_JOB_ID.fetch_add(1, Ordering::Relaxed);
        DISPATCHER.with(|cell| {
            let mut slot = cell.borrow_mut();
            if slot.is_none() {
                let sink_hwnd_raw = ensure_sink_window()?;
                *slot = Some(ThreadDispatcher {
                    sink_hwnd_raw,
                    pending: HashMap::new(),
                    completed: Arc::new(Mutex::new(VecDeque::new())),
                });
            }
            let disp = slot.as_mut()?;
            disp.pending.insert(job_id, pending);
            Some((job_id, disp.sink_hwnd_raw, Arc::clone(&disp.completed)))
        })
    }

    pub(super) fn post_completion(
        sink_hwnd_raw: isize,
        completed: &CompletedPdfQueue,
        job_id: u64,
        png_opt: Option<Vec<u8>>,
    ) {
        if let Ok(mut queue) = completed.lock() {
            queue.push_back((job_id, png_opt));
        }
        if sink_hwnd_raw != 0 {
            let hwnd = HWND(sink_hwnd_raw as *mut core::ffi::c_void);
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_PDF_DEFERRAL_READY, WPARAM(0), LPARAM(0));
            }
        }
    }

    fn drain_completed_on_ui_thread() {
        let ready_items: Vec<(PendingPdfDeferral, Option<Vec<u8>>)> = DISPATCHER.with(|cell| {
            let mut slot = cell.borrow_mut();
            let Some(disp) = slot.as_mut() else {
                return Vec::new();
            };
            let mut drained = Vec::new();
            let mut raw_done = Vec::new();
            if let Ok(mut q) = disp.completed.lock() {
                while let Some(item) = q.pop_front() {
                    raw_done.push(item);
                }
            }
            for (job_id, png_opt) in raw_done {
                if let Some(pending) = disp.pending.remove(&job_id) {
                    drained.push((pending, png_opt));
                }
            }
            drained
        });

        for (pending, png_opt) in ready_items {
            match png_opt {
                Some(png) if !png.is_empty() => {
                    let headers = preview_cacheable_headers("image/png", png.len());
                    let _ = respond_with_slice(
                        &pending.env,
                        &pending.args,
                        200,
                        "OK",
                        &headers,
                        Some(png.as_slice()),
                    );
                }
                _ => {
                    let _ = respond_with_slice(
                        &pending.env,
                        &pending.args,
                        404,
                        "Not Found",
                        PLAIN_NO_STORE_HEADERS,
                        None,
                    );
                }
            }
            unsafe {
                let _ = pending.deferral.Complete();
            }
        }
    }

    /// Releases all pending STA COM deferral objects and destroys the message-only sink window
    /// on the current UI thread before `OleUninitialize()` runs during shell shutdown.
    pub(super) fn clear_current_thread() {
        let taken = DISPATCHER.with(|cell| cell.borrow_mut().take());
        if let Some(mut disp) = taken {
            disp.pending.clear();
            if let Ok(mut q) = disp.completed.lock() {
                q.clear();
            }
            if disp.sink_hwnd_raw != 0 {
                let hwnd = HWND(disp.sink_hwnd_raw as *mut core::ffi::c_void);
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
        }
    }

    unsafe extern "system" fn sink_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_PDF_DEFERRAL_READY {
            drain_completed_on_ui_thread();
            return LRESULT(0);
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }
}

/// Releases any thread-local STA WebView2 PDF deferral COM objects and destroys the hidden
/// `HWND_MESSAGE` dispatcher window on the current UI thread before `OleUninitialize()`.
#[cfg(windows)]
pub(crate) fn clear_pdf_deferral_dispatcher_on_current_thread() {
    pdf_deferral::clear_current_thread();
}

/// Configuration for creating a locked-down `WebViewHost` instance.
#[cfg(windows)]
pub struct WebViewConfig {
    pub parent_hwnd: windows::Win32::Foundation::HWND,
    pub user_data_dir: PathBuf,
    pub initial_url: String,
    pub enable_web_messages: bool,
    pub transparent_background: bool,
    pub dark_mode: bool,
    pub registry: std::sync::Arc<std::sync::Mutex<PreviewResourceRegistry>>,
    pub inbound_tx: std::sync::mpsc::Sender<UiToHost>,
    pub notify_msg: u32,
}

/// Embedded WebView2 controller locked strictly to `UI_ORIGIN` and `PREVIEW_ORIGIN`.
#[cfg(windows)]
pub struct WebViewHost {
    controller: webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller,
    webview: webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2,
    tokens: EventTokens,
    closed: bool,
}

#[cfg(windows)]
struct EventTokens {
    web_resource: i64,
    navigation_starting: i64,
    new_window: i64,
    web_message: Option<i64>,
    accelerator_key: Option<i64>,
}

#[cfg(windows)]
impl WebViewHost {
    /// Creates an embedded WebView2 environment and controller inside `config.parent_hwnd`.
    pub fn create(config: WebViewConfig) -> Result<Self> {
        Self::create_with_env(config, None)
    }

    /// Creates an embedded WebView2 controller reusing `shared_env` when provided.
    pub fn create_with_env(
        config: WebViewConfig,
        shared_env: Option<&SharedWebViewEnvironment>,
    ) -> Result<Self> {
        use std::cell::RefCell;
        use std::rc::Rc;
        use webview2_com::CreateCoreWebView2ControllerCompletedHandler;
        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller;

        if !is_allowed_webview_url(&config.initial_url) {
            anyhow::bail!(
                "refused disallowed initial WebView2 URL: {}",
                config.initial_url
            );
        }

        let environment = match shared_env {
            Some(existing) => existing.0.clone(),
            None => SharedWebViewEnvironment::create(&config.user_data_dir)?.0,
        };

        let parent_hwnd = config.parent_hwnd;
        let controller_slot: Rc<RefCell<Option<ICoreWebView2Controller>>> =
            Rc::new(RefCell::new(None));
        let controller_slot_cb = Rc::clone(&controller_slot);
        let env_for_controller = environment.clone();

        CreateCoreWebView2ControllerCompletedHandler::wait_for_async_operation(
            Box::new(move |handler| unsafe {
                env_for_controller
                    .CreateCoreWebView2Controller(parent_hwnd, &handler)
                    .map_err(webview2_com::Error::WindowsError)
            }),
            Box::new(move |result, controller| {
                result?;
                *controller_slot_cb.borrow_mut() = controller;
                Ok(())
            }),
        )
        .map_err(|err| anyhow::anyhow!("WebView2 controller creation failed: {err}"))?;

        let controller = controller_slot
            .borrow_mut()
            .take()
            .ok_or_else(|| anyhow::anyhow!("WebView2 controller unavailable"))?;
        Self::finalize_controller(environment, controller, config, true)
    }

    /// Creates an embedded WebView2 controller asynchronously on the current UI STA thread
    /// using an already-created `shared_env`, without blocking or pumping a nested modal loop.
    pub fn create_controller_async<F: FnOnce(Result<Self>) + 'static>(
        shared_env: &SharedWebViewEnvironment,
        config: WebViewConfig,
        initially_visible: bool,
        on_complete: F,
    ) {
        use std::cell::RefCell;
        use std::rc::Rc;
        use webview2_com::CreateCoreWebView2ControllerCompletedHandler;

        if !is_allowed_webview_url(&config.initial_url) {
            on_complete(Err(anyhow::anyhow!(
                "refused disallowed initial WebView2 URL: {}",
                config.initial_url
            )));
            return;
        }

        let environment = shared_env.0.clone();
        let parent_hwnd = config.parent_hwnd;
        let callback = Rc::new(RefCell::new(Some(on_complete)));
        let cfg_slot = Rc::new(RefCell::new(Some(config)));
        let cb_for_handler = Rc::clone(&callback);
        let cfg_for_handler = Rc::clone(&cfg_slot);
        let env_for_handler = environment.clone();

        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
            move |result, controller| {
                let cb_opt = cb_for_handler.borrow_mut().take();
                let cfg_opt = cfg_for_handler.borrow_mut().take();
                if let Some(cb) = cb_opt {
                    match (result, controller, cfg_opt) {
                        (Ok(()), Some(ctrl), Some(cfg)) => {
                            let built = Self::finalize_controller(
                                env_for_handler.clone(),
                                ctrl,
                                cfg,
                                initially_visible,
                            );
                            cb(built);
                        }
                        (Err(err), _, _) => {
                            cb(Err(anyhow::anyhow!(
                                "WebView2 controller creation failed: {err}"
                            )));
                        }
                        (Ok(()), None, _) => {
                            cb(Err(anyhow::anyhow!("WebView2 controller unavailable")));
                        }
                        (Ok(()), Some(_), None) => {
                            cb(Err(anyhow::anyhow!("WebView2 config consumed")));
                        }
                    }
                }
                Ok(())
            },
        ));

        if let Err(err) = unsafe { environment.CreateCoreWebView2Controller(parent_hwnd, &handler) }
            && let Some(cb) = callback.borrow_mut().take()
        {
            let _ = cfg_slot.borrow_mut().take();
            cb(Err(anyhow::anyhow!(
                "CreateCoreWebView2Controller failed: {err}"
            )));
        }
    }

    fn finalize_controller(
        environment: webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment,
        controller: webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller,
        config: WebViewConfig,
        initially_visible: bool,
    ) -> Result<Self> {
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_KEY_EVENT_KIND, COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN,
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
            COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL, ICoreWebView2_22,
            ICoreWebView2File, ICoreWebView2Settings3, ICoreWebView2Settings4,
            ICoreWebView2Settings5, ICoreWebView2Settings6, ICoreWebView2Settings8,
            ICoreWebView2WebMessageReceivedEventArgs2,
        };
        use webview2_com::{
            AcceleratorKeyPressedEventHandler, NavigationStartingEventHandler,
            NewWindowRequestedEventHandler, WebMessageReceivedEventHandler,
            WebResourceRequestedEventHandler, take_pwstr,
        };
        use windows::Win32::Foundation::{LPARAM, RECT, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, PostMessageW, WM_CLOSE};
        use windows::core::{HSTRING, Interface, PWSTR, w};

        let parent_hwnd = config.parent_hwnd;
        let webview = unsafe { controller.CoreWebView2() }?;
        apply_background_color(&controller, config.transparent_background, config.dark_mode);
        if let Ok(controller3) =
            controller
                .cast::<webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller3>()
        {
            unsafe {
                let _ = controller3.SetBoundsMode(
                    webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_BOUNDS_MODE_USE_RAW_PIXELS,
                );
                let _ = controller3.SetShouldDetectMonitorScaleChanges(true);
            }
        }

        // Lock down browser chrome and host-object capabilities.
        let settings = unsafe { webview.Settings() }?;
        unsafe {
            settings.SetIsScriptEnabled(true)?;
            settings.SetIsWebMessageEnabled(config.enable_web_messages)?;
            settings.SetAreDefaultContextMenusEnabled(false)?;
            settings.SetAreDevToolsEnabled(false)?;
            settings.SetIsStatusBarEnabled(false)?;
            settings.SetAreDefaultScriptDialogsEnabled(false)?;
            settings.SetIsZoomControlEnabled(false)?;
            settings.SetAreHostObjectsAllowed(false)?;
            settings.SetIsBuiltInErrorPageEnabled(false)?;
            if let Ok(settings3) = settings.cast::<ICoreWebView2Settings3>() {
                let _ = settings3.SetAreBrowserAcceleratorKeysEnabled(false);
            }
            if let Ok(settings4) = settings.cast::<ICoreWebView2Settings4>() {
                let _ = settings4.SetIsPasswordAutosaveEnabled(false);
                let _ = settings4.SetIsGeneralAutofillEnabled(false);
            }
            if let Ok(settings5) = settings.cast::<ICoreWebView2Settings5>() {
                let _ = settings5.SetIsPinchZoomEnabled(false);
            }
            if let Ok(settings6) = settings.cast::<ICoreWebView2Settings6>() {
                let _ = settings6.SetIsSwipeNavigationEnabled(false);
            }
            if let Ok(settings8) = settings.cast::<ICoreWebView2Settings8>() {
                let _ = settings8.SetIsReputationCheckingRequired(false);
            }
        }

        // Intercept ALL resource loads (including sandboxed/OOPIF preview frames) and deny
        // anything outside UI_ORIGIN / PREVIEW_ORIGIN.
        let filter_applied = webview
            .cast::<ICoreWebView2_22>()
            .and_then(|wv22| unsafe {
                wv22.AddWebResourceRequestedFilterWithRequestSourceKinds(
                    w!("*"),
                    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                    COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
                )
            })
            .is_ok();
        if !filter_applied {
            unsafe {
                webview.AddWebResourceRequestedFilter(
                    w!("*"),
                    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                )?;
            }
        }

        let registry = config.registry;
        let env_for_resources = environment.clone();
        let mut web_resource_token = 0i64;
        let resource_handler =
            WebResourceRequestedEventHandler::create(Box::new(move |_sender, args| {
                let Some(args) = args else {
                    return Ok(());
                };
                let request = unsafe { args.Request()? };
                let mut uri_pwstr = PWSTR::null();
                unsafe { request.Uri(&mut uri_pwstr)? };
                let uri = take_pwstr(uri_pwstr);
                let range_header = unsafe { request.Headers() }.ok().and_then(|headers| {
                    let mut val = PWSTR::null();
                    unsafe { headers.GetHeader(w!("Range"), &mut val) }.ok()?;
                    let s = take_pwstr(val);
                    (!s.trim().is_empty()).then_some(s)
                });

                if !is_allowed_webview_url(&uri) {
                    return pdf_deferral::respond_with_slice(
                        &env_for_resources,
                        &args,
                        403,
                        "Forbidden",
                        PLAIN_NO_STORE_HEADERS,
                        None,
                    );
                }

                // Lock-free, zero-copy path for embedded UI_ORIGIN assets.
                if let Some(subpath) = extract_origin_subpath(&uri, UI_ORIGIN) {
                    return with_ui_asset_response_slice(
                        subpath,
                        |status, reason, headers, body_opt| {
                            pdf_deferral::respond_with_slice(
                                &env_for_resources,
                                &args,
                                status,
                                reason,
                                headers,
                                body_opt,
                            )
                        },
                    );
                }

                // Async deferred path for lazy PDF page rasterization: cache misses offload to the
                // persistent background MTA render thread via args.GetDeferral() instead of blocking
                // the Win32 UI STA thread.
                if let Some(subpath) = extract_origin_subpath(&uri, PREVIEW_ORIGIN)
                    && !subpath.is_empty()
                    && !has_invalid_subpath(subpath)
                    && let Some((doc_token, page)) = crate::preview::parse_pdf_page_subpath(subpath)
                {
                    let lookup = match registry.lock() {
                        Ok(guard) => guard.lookup_pdf_page_or_source(doc_token, page),
                        Err(_) => {
                            return pdf_deferral::respond_with_slice(
                                &env_for_resources,
                                &args,
                                403,
                                "Forbidden",
                                PLAIN_NO_STORE_HEADERS,
                                None,
                            );
                        }
                    };
                    return match lookup {
                        crate::preview::PdfPageLookup::Hit(png_bytes) => {
                            let headers = preview_cacheable_headers("image/png", png_bytes.len());
                            pdf_deferral::respond_with_slice(
                                &env_for_resources,
                                &args,
                                200,
                                "OK",
                                &headers,
                                (!png_bytes.is_empty()).then_some(png_bytes.as_slice()),
                            )
                        }
                        crate::preview::PdfPageLookup::NotFound => {
                            pdf_deferral::respond_with_slice(
                                &env_for_resources,
                                &args,
                                404,
                                "Not Found",
                                PLAIN_NO_STORE_HEADERS,
                                None,
                            )
                        }
                        crate::preview::PdfPageLookup::Miss(backing) => {
                            let deferral = unsafe { args.GetDeferral()? };
                            let Some((job_id, sink_hwnd_raw, completed)) =
                                pdf_deferral::register_pending(pdf_deferral::PendingPdfDeferral {
                                    args: args.clone(),
                                    deferral: deferral.clone(),
                                    env: env_for_resources.clone(),
                                })
                            else {
                                let _ = pdf_deferral::respond_with_slice(
                                    &env_for_resources,
                                    &args,
                                    404,
                                    "Not Found",
                                    PLAIN_NO_STORE_HEADERS,
                                    None,
                                );
                                unsafe {
                                    let _ = deferral.Complete();
                                }
                                return Ok(());
                            };
                            let registry_for_cache = std::sync::Arc::clone(&registry);
                            let token_owned = doc_token.to_string();
                            crate::preview::render_pdf_page_async(
                                token_owned.clone(),
                                backing,
                                page,
                                move |png_opt| {
                                    if let Some(ref png) = png_opt
                                        && let Ok(mut guard) = registry_for_cache.lock()
                                    {
                                        guard.cache_pdf_page(&token_owned, page, png.clone());
                                    }
                                    pdf_deferral::post_completion(
                                        sink_hwnd_raw,
                                        &completed,
                                        job_id,
                                        png_opt,
                                    );
                                },
                            );
                            Ok(())
                        }
                    };
                }

                // On-demand resident file streaming (e.g. clipboard images `/res/cb-{id}`): release
                // the registry lock before bounded non-hydrating disk I/O so the main UI thread
                // never eagerly `fs::read`s screenshots during state updates.
                if let Some(subpath) = extract_origin_subpath(&uri, PREVIEW_ORIGIN)
                    && !subpath.is_empty()
                    && !has_invalid_subpath(subpath)
                {
                    let resident_ref = match registry.lock() {
                        Ok(guard) => {
                            if guard.get(subpath).is_none() {
                                guard
                                    .get_resident_file(subpath)
                                    .or_else(|| {
                                        subpath
                                            .strip_prefix("preview/")
                                            .and_then(|tok| guard.get_resident_file(tok))
                                    })
                                    .map(|(mime, path, max_bytes)| {
                                        (mime.to_string(), path.to_path_buf(), max_bytes)
                                    })
                            } else {
                                None
                            }
                        }
                        Err(_) => {
                            return pdf_deferral::respond_with_slice(
                                &env_for_resources,
                                &args,
                                403,
                                "Forbidden",
                                PLAIN_NO_STORE_HEADERS,
                                None,
                            );
                        }
                    };
                    if let Some((mime, path, max_bytes)) = resident_ref {
                        if crate::preview::is_path_cloud_placeholder_or_disallowed(&path) {
                            return pdf_deferral::respond_with_slice(
                                &env_for_resources,
                                &args,
                                404,
                                "Not Found",
                                PLAIN_NO_STORE_HEADERS,
                                None,
                            );
                        }
                        let bytes = match crate::preview::read_resident_bounded(&path, max_bytes) {
                            crate::preview::ResidentRead::Bytes(b) if !b.is_empty() => b,
                            _ => {
                                return pdf_deferral::respond_with_slice(
                                    &env_for_resources,
                                    &args,
                                    404,
                                    "Not Found",
                                    PLAIN_NO_STORE_HEADERS,
                                    None,
                                );
                            }
                        };
                        if let Some(hdr) = range_header.as_deref()
                            && let Some(parsed) = parse_single_byte_range(hdr, bytes.len())
                        {
                            return match parsed {
                                ParsedByteRange::Satisfiable(start, end) => {
                                    let slice = &bytes[start..=end];
                                    let headers = preview_partial_headers(
                                        &mime,
                                        slice.len(),
                                        start,
                                        end,
                                        bytes.len(),
                                    );
                                    pdf_deferral::respond_with_slice(
                                        &env_for_resources,
                                        &args,
                                        206,
                                        "Partial Content",
                                        &headers,
                                        Some(slice),
                                    )
                                }
                                ParsedByteRange::Unsatisfiable => {
                                    let headers = range_not_satisfiable_headers(bytes.len());
                                    pdf_deferral::respond_with_slice(
                                        &env_for_resources,
                                        &args,
                                        416,
                                        "Range Not Satisfiable",
                                        &headers,
                                        None,
                                    )
                                }
                            };
                        }
                        let headers = preview_cacheable_headers(&mime, bytes.len());
                        return pdf_deferral::respond_with_slice(
                            &env_for_resources,
                            &args,
                            200,
                            "OK",
                            &headers,
                            Some(bytes.as_slice()),
                        );
                    }
                }

                // Zero-copy slice path for icons, HTML previews, images, and audio/video Range requests:
                // passes `&bytes[start..=end]` directly to SHCreateMemStream without `.to_vec()`.
                match registry.lock() {
                    Ok(guard) => with_virtual_response_slice(
                        &uri,
                        range_header.as_deref(),
                        &guard,
                        |status, reason, headers, body_opt| {
                            pdf_deferral::respond_with_slice(
                                &env_for_resources,
                                &args,
                                status,
                                reason,
                                headers,
                                body_opt,
                            )
                        },
                    ),
                    Err(_) => pdf_deferral::respond_with_slice(
                        &env_for_resources,
                        &args,
                        403,
                        "Forbidden",
                        PLAIN_NO_STORE_HEADERS,
                        None,
                    ),
                }
            }));
        unsafe {
            webview.add_WebResourceRequested(&resource_handler, &mut web_resource_token)?;
        }

        // Block any top-level or subframe navigation outside UI_ORIGIN / PREVIEW_ORIGIN.
        let mut nav_token = 0i64;
        let nav_handler = NavigationStartingEventHandler::create(Box::new(move |_sender, args| {
            let Some(args) = args else {
                return Ok(());
            };
            let mut uri_pwstr = PWSTR::null();
            unsafe { args.Uri(&mut uri_pwstr)? };
            let uri = take_pwstr(uri_pwstr);
            if !is_allowed_webview_url(&uri) {
                unsafe { args.SetCancel(true)? };
            }
            Ok(())
        }));
        unsafe {
            webview.add_NavigationStarting(&nav_handler, &mut nav_token)?;
        }

        // Prevent target="_blank" / window.open() from launching external windows.
        let mut new_win_token = 0i64;
        let new_win_handler =
            NewWindowRequestedEventHandler::create(Box::new(move |_sender, args| {
                if let Some(args) = args {
                    unsafe { args.SetHandled(true)? };
                }
                Ok(())
            }));
        unsafe {
            webview.add_NewWindowRequested(&new_win_handler, &mut new_win_token)?;
        }

        let web_message_token = if config.enable_web_messages {
            let mut token = 0i64;
            let tx = config.inbound_tx;
            let notify_raw = parent_hwnd.0 as isize;
            let notify_msg = config.notify_msg;
            let initial_url = config.initial_url.clone();
            let msg_handler =
                WebMessageReceivedEventHandler::create(Box::new(move |_sender, args| {
                    let Some(args) = args else {
                        return Ok(());
                    };
                    let mut json_pwstr = PWSTR::null();
                    unsafe { args.WebMessageAsJson(&mut json_pwstr)? };
                    let json = take_pwstr(json_pwstr);
                    if let Ok(mut decoded) = decode_ui_message(&json) {
                        // The same bridge also hosts local previews. Restrict file and
                        // run messages to the corresponding bundled top-level page.
                        if matches!(
                            decoded,
                            UiToHost::AgentWindowReady
                                | UiToHost::AgentRpc { .. }
                                | UiToHost::AgentDropFiles { .. }
                                | UiToHost::AgentStartRun { .. }
                                | UiToHost::AgentApprove { .. }
                                | UiToHost::AgentCancel { .. }
                                | UiToHost::AgentPickWorkspace
                                | UiToHost::AgentSetApprovalPolicy { .. }
                                | UiToHost::AgentSetThinkingLevel { .. }
                                | UiToHost::AgentSelectModel { .. }
                                | UiToHost::AgentOpenTerminal { .. }
                                | UiToHost::OpenAgentWindow { .. }
                                | UiToHost::PromoteQaToAgent
                                | UiToHost::AgentSearchFiles { .. }
                                | UiToHost::AskAgentWithFiles { .. }
                        ) {
                            let mut source = PWSTR::null();
                            unsafe { args.Source(&mut source)? };
                            let source = take_pwstr(source);
                            if !allows_agent_message(&initial_url, &source, &decoded) {
                                return Ok(());
                            }
                        }
                        if let UiToHost::AgentDropFiles { ref mut paths, .. } = decoded
                            && let Ok(args2) =
                                args.cast::<ICoreWebView2WebMessageReceivedEventArgs2>()
                            && let Ok(objects) = unsafe { args2.AdditionalObjects() }
                        {
                            let mut count = 0u32;
                            if unsafe { objects.Count(&mut count) }.is_ok() {
                                for idx in 0..count.min(crate::drag_drop::MAX_AGENT_FILES as u32) {
                                    if let Ok(item) = unsafe { objects.GetValueAtIndex(idx) }
                                        && let Ok(file) = item.cast::<ICoreWebView2File>()
                                    {
                                        let mut path_pwstr = PWSTR::null();
                                        if unsafe { file.Path(&mut path_pwstr) }.is_ok() {
                                            let path = take_pwstr(path_pwstr);
                                            if !path.trim().is_empty() {
                                                paths.push(path);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        let _ = tx.send(decoded);
                        let hwnd =
                            windows::Win32::Foundation::HWND(notify_raw as *mut core::ffi::c_void);
                        unsafe {
                            let _ = PostMessageW(Some(hwnd), notify_msg, WPARAM(0), LPARAM(0));
                        }
                    }
                    Ok(())
                }));
            unsafe {
                webview.add_WebMessageReceived(&msg_handler, &mut token)?;
            }
            Some(token)
        } else {
            None
        };

        let accelerator_key_token = if !config.enable_web_messages {
            let mut token = 0i64;
            let parent_raw = parent_hwnd.0 as isize;
            let accel_handler =
                AcceleratorKeyPressedEventHandler::create(Box::new(move |_sender, args| {
                    let Some(args) = args else {
                        return Ok(());
                    };
                    let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                    let mut vk = 0u32;
                    unsafe {
                        args.KeyEventKind(&mut kind)?;
                        args.VirtualKey(&mut vk)?;
                    }
                    if kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN && (vk == 0x1B || vk == 0x20) {
                        unsafe {
                            args.SetHandled(true)?;
                            let hwnd = windows::Win32::Foundation::HWND(
                                parent_raw as *mut core::ffi::c_void,
                            );
                            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                        }
                    }
                    Ok(())
                }));
            unsafe {
                controller.add_AcceleratorKeyPressed(&accel_handler, &mut token)?;
            }
            Some(token)
        } else {
            None
        };

        let mut rect = RECT::default();
        unsafe {
            let _ = GetClientRect(parent_hwnd, &mut rect);
            controller.SetBounds(RECT {
                left: 0,
                top: 0,
                right: rect.right.max(1),
                bottom: rect.bottom.max(1),
            })?;
            controller.SetIsVisible(initially_visible)?;
            webview.Navigate(&HSTRING::from(config.initial_url.as_str()))?;
        }

        Ok(Self {
            controller,
            webview,
            tokens: EventTokens {
                web_resource: web_resource_token,
                navigation_starting: nav_token,
                new_window: new_win_token,
                web_message: web_message_token,
                accelerator_key: accelerator_key_token,
            },
            closed: false,
        })
    }

    /// Sends a serialized `HostToUi` message to the frontend JavaScript bridge.
    pub fn post_message(&self, message: &crate::protocol::HostToUi) -> Result<()> {
        let json = serde_json::to_string(message)?;
        let wide = windows::core::HSTRING::from(json.as_str());
        unsafe {
            self.webview.PostWebMessageAsJson(&wide)?;
        }
        Ok(())
    }

    /// Sets WebView2 composition background (`A = 0` only when live DWM backdrop succeeded;
    /// otherwise opaque `A = 255` matching the active theme so DirectWrite ClearType stays enabled).
    pub fn set_background_mode(&self, transparent: bool, dark_mode: bool) {
        apply_background_color(&self.controller, transparent, dark_mode);
    }

    /// Navigates strictly within `UI_ORIGIN` or `PREVIEW_ORIGIN`.
    pub fn navigate(&self, url: &str) -> Result<()> {
        if !is_allowed_webview_url(url) {
            anyhow::bail!("blocked navigation to disallowed origin: {url}");
        }
        let wide = windows::core::HSTRING::from(url);
        unsafe {
            self.webview.Navigate(&wide)?;
        }
        Ok(())
    }

    /// Updates controller bounds to match the parent client area in physical pixels.
    pub fn resize(&self, width: i32, height: i32) -> Result<()> {
        use windows::Win32::Foundation::RECT;
        unsafe {
            self.controller.SetBounds(RECT {
                left: 0,
                top: 0,
                right: width.max(1),
                bottom: height.max(1),
            })?;
        }
        Ok(())
    }

    /// A DPI transition can change non-client margins even if the outer size was unchanged.
    pub(crate) fn sync_parent_geometry(
        &self,
        hwnd: windows::Win32::Foundation::HWND,
    ) -> Result<()> {
        let mut client = windows::Win32::Foundation::RECT::default();
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::GetClientRect(hwnd, &mut client)?;
        }
        self.resize(client.right, client.bottom)?;
        self.notify_parent_window_position_changed()
    }

    /// Notifies WebView2 that its host window moved or crossed a monitor/DPI boundary so
    /// IME candidate popups and composition coordinates stay anchored accurately.
    pub fn notify_parent_window_position_changed(&self) -> Result<()> {
        unsafe {
            self.controller.NotifyParentWindowPositionChanged()?;
        }
        Ok(())
    }

    /// Shows or hides the WebView2 surface.
    pub fn set_visible(&self, visible: bool) -> Result<()> {
        unsafe {
            self.controller.SetIsVisible(visible)?;
        }
        Ok(())
    }

    /// Moves keyboard focus into the embedded WebView2 document.
    pub fn focus(&self) -> Result<()> {
        use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC;
        unsafe {
            self.controller
                .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC)?;
        }
        Ok(())
    }

    /// Returns `true` if WebView2 currently reports this renderer as suspended.
    pub fn is_suspended(&self) -> bool {
        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3;
        use windows::core::{BOOL, Interface};

        let Ok(wv3) = self.webview.cast::<ICoreWebView2_3>() else {
            return false;
        };
        let mut suspended = BOOL(0);
        unsafe { wv3.IsSuspended(&mut suspended) }.is_ok() && suspended.as_bool()
    }

    /// Explicitly resumes a previously suspended WebView2 renderer before showing it again.
    pub fn resume(&self) -> Result<()> {
        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3;
        use windows::core::Interface;

        if let Ok(wv3) = self.webview.cast::<ICoreWebView2_3>() {
            unsafe {
                let _ = wv3.Resume();
            }
        }
        Ok(())
    }

    /// Requests WebView2 to suspend this hidden renderer (`ICoreWebView2_3::TrySuspend`)
    /// and invokes `on_complete(succeeded)` once the async result settles (or immediately with
    /// `false` if suspension is unavailable or rejected).
    pub fn try_suspend_with_callback<F: FnOnce(bool) + 'static>(
        &self,
        on_complete: F,
    ) -> Result<()> {
        use std::cell::RefCell;
        use std::rc::Rc;
        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3;
        use webview2_com::TrySuspendCompletedHandler;
        use windows::core::Interface;

        let callback = Rc::new(RefCell::new(Some(on_complete)));
        let Ok(wv3) = self.webview.cast::<ICoreWebView2_3>() else {
            if let Some(cb) = callback.borrow_mut().take() {
                cb(false);
            }
            return Ok(());
        };
        let cb_slot = Rc::clone(&callback);
        let handler = TrySuspendCompletedHandler::create(Box::new(move |res, successful| {
            if let Some(cb) = cb_slot.borrow_mut().take() {
                cb(res.is_ok() && successful);
            }
            Ok(())
        }));
        if unsafe { wv3.TrySuspend(&handler) }.is_err()
            && let Some(cb) = callback.borrow_mut().take()
        {
            cb(false);
        }
        Ok(())
    }

    /// Requests WebView2 to suspend this hidden renderer (`ICoreWebView2_3::TrySuspend`)
    /// so idle windows consume minimal CPU and working-set RAM.
    pub fn try_suspend(&self) -> Result<()> {
        self.try_suspend_with_callback(|_| {})
    }

    /// Hints WebView2 to reclaim renderer memory while hidden (`COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW`).
    pub fn set_low_memory_target(&self) -> Result<()> {
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, ICoreWebView2_19,
        };
        use windows::core::Interface;

        if let Ok(wv19) = self.webview.cast::<ICoreWebView2_19>() {
            unsafe {
                let _ = wv19.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW);
            }
        }
        Ok(())
    }

    /// Restores normal memory budget when showing a previously hidden WebView2 surface.
    pub fn set_normal_memory_target(&self) -> Result<()> {
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL, ICoreWebView2_19,
        };
        use windows::core::Interface;

        if let Ok(wv19) = self.webview.cast::<ICoreWebView2_19>() {
            unsafe {
                let _ =
                    wv19.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL);
            }
        }
        Ok(())
    }

    /// Explicitly detaches event handlers and closes the WebView2 controller.
    pub fn close(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        unsafe {
            let _ = self
                .webview
                .remove_WebResourceRequested(self.tokens.web_resource);
            let _ = self
                .webview
                .remove_NavigationStarting(self.tokens.navigation_starting);
            let _ = self
                .webview
                .remove_NewWindowRequested(self.tokens.new_window);
            if let Some(token) = self.tokens.web_message {
                let _ = self.webview.remove_WebMessageReceived(token);
            }
            if let Some(token) = self.tokens.accelerator_key {
                let _ = self.controller.remove_AcceleratorKeyPressed(token);
            }
            let _ = self.controller.Close();
        }
    }
}

#[cfg(windows)]
impl Drop for WebViewHost {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_background_color_uses_opaque_theme_rgb_when_backdrop_inactive() {
        assert_eq!(default_background_color_rgba(true, false), (0, 0, 0, 0));
        assert_eq!(default_background_color_rgba(true, true), (0, 0, 0, 0));

        let light = default_background_color_rgba(false, false);
        assert_eq!(
            light.0, 255,
            "inactive backdrop must be opaque for ClearType"
        );
        assert_eq!(light, (255, 250, 248, 245));

        let dark = default_background_color_rgba(false, true);
        assert_eq!(
            dark.0, 255,
            "inactive backdrop must be opaque for ClearType"
        );
        assert_eq!(dark, (255, 24, 24, 27));
    }

    #[test]
    fn virtual_gateway_serves_ui_and_preview_and_forbids_external_origins() {
        let mut registry = PreviewResourceRegistry::new();
        registry.insert(
            "doc/tok-1".to_string(),
            "text/html; charset=utf-8".to_string(),
            b"<html><body>Preview</body></html>".to_vec(),
        );
        registry.insert(
            "res/img-1".to_string(),
            "image/png".to_string(),
            vec![0x89, 0x50, 0x4E, 0x47],
        );

        let root_ui = resolve_virtual_request(UI_ORIGIN, &registry);
        assert_eq!(root_ui.status, 200);
        assert!(!root_ui.body.is_empty());
        assert!(root_ui.headers.contains("Content-Security-Policy:"));
        assert!(!root_ui.headers.contains("Access-Control-Allow-Origin"));

        let slash_ui = resolve_virtual_request(&format!("{UI_ORIGIN}/?theme=dark#top"), &registry);
        assert_eq!(slash_ui.status, 200);
        assert_eq!(slash_ui.body, root_ui.body);

        for shell_asset in ["preview.html", "preview.js", "preview.css"] {
            let resp = resolve_virtual_request(&format!("{UI_ORIGIN}/{shell_asset}"), &registry);
            assert_eq!(resp.status, 200, "expected 200 for {shell_asset}");
            assert!(!resp.body.is_empty(), "expected body for {shell_asset}");
            if shell_asset.ends_with(".html") {
                assert!(resp.headers.contains("Content-Security-Policy:"));
            }
        }

        let doc_resp =
            resolve_virtual_request(&format!("{PREVIEW_ORIGIN}/doc/tok-1?sheet=0"), &registry);
        assert_eq!(doc_resp.status, 200);
        assert_eq!(doc_resp.body, b"<html><body>Preview</body></html>");
        assert!(
            doc_resp
                .headers
                .contains("Cross-Origin-Resource-Policy: cross-origin")
        );

        let res_resp = resolve_virtual_request(&format!("{PREVIEW_ORIGIN}/res/img-1"), &registry);
        assert_eq!(res_resp.status, 200);
        assert_eq!(res_resp.body, vec![0x89, 0x50, 0x4E, 0x47]);
        assert!(res_resp.headers.contains("Access-Control-Allow-Origin: *"));
        assert!(res_resp.headers.contains("Accept-Ranges: bytes"));
        assert!(res_resp.headers.contains("Content-Length: 4"));
        assert!(
            res_resp
                .headers
                .contains("Cross-Origin-Resource-Policy: cross-origin")
        );

        let partial = resolve_virtual_request_with_range(
            &format!("{PREVIEW_ORIGIN}/res/img-1"),
            Some("bytes=0-1"),
            &registry,
        );
        assert_eq!(partial.status, 206);
        assert_eq!(partial.body, vec![0x89, 0x50]);
        assert!(partial.headers.contains("Content-Range: bytes 0-1/4"));
        assert!(partial.headers.contains("Content-Length: 2"));

        let open_ended = resolve_virtual_request_with_range(
            &format!("{PREVIEW_ORIGIN}/res/img-1"),
            Some("bytes=2-"),
            &registry,
        );
        assert_eq!(open_ended.status, 206);
        assert_eq!(open_ended.body, vec![0x4E, 0x47]);
        assert!(open_ended.headers.contains("Content-Range: bytes 2-3/4"));

        let suffix = resolve_virtual_request_with_range(
            &format!("{PREVIEW_ORIGIN}/res/img-1"),
            Some("bytes=-2"),
            &registry,
        );
        assert_eq!(suffix.status, 206);
        assert_eq!(suffix.body, vec![0x4E, 0x47]);
        assert!(suffix.headers.contains("Content-Range: bytes 2-3/4"));

        let oob = resolve_virtual_request_with_range(
            &format!("{PREVIEW_ORIGIN}/res/img-1"),
            Some("bytes=999-"),
            &registry,
        );
        assert_eq!(oob.status, 416);
        assert!(oob.body.is_empty());
        assert!(oob.headers.contains("Content-Range: bytes */4"));

        let missing = resolve_virtual_request(&format!("{PREVIEW_ORIGIN}/doc/missing"), &registry);
        assert_eq!(missing.status, 404);
        assert!(missing.body.is_empty());

        let traversal = resolve_virtual_request(&format!("{UI_ORIGIN}/../secret"), &registry);
        assert_eq!(traversal.status, 403);
        assert!(traversal.body.is_empty());

        for blocked in [
            "https://example.com/script.js",
            "http://127.0.0.1:8080/api",
            "ws://localhost:9000",
            "file:///C:/Windows/win.ini",
            "https://lumen-ui.invalid.evil.com/index.html",
            "javascript:alert(1)",
        ] {
            let resp = resolve_virtual_request(blocked, &registry);
            assert_eq!(resp.status, 403, "expected 403 for {blocked}");
            assert!(resp.body.is_empty(), "expected empty body for {blocked}");
        }
    }

    #[test]
    fn agent_drop_paths_can_only_come_from_native_file_objects() {
        let msg = decode_ui_message(
            r#"{"type":"agent_drop_files","draft_id":1,"paths":["C:\\fake.txt"]}"#,
        )
        .unwrap();
        assert!(matches!(&msg, UiToHost::AgentDropFiles { paths, .. } if paths.is_empty()));
        let agent = crate::agent_window::agent_url();
        assert!(allows_agent_message(&agent, &agent, &msg));
        assert!(!allows_agent_message(&agent, PREVIEW_ORIGIN, &msg));
        assert!(!allows_agent_message(UI_ORIGIN, &agent, &msg));
        let ask = UiToHost::AskAgentWithFiles {
            paths: vec![],
            prompt: None,
        };
        assert!(allows_agent_message(
            UI_ORIGIN,
            &format!("{UI_ORIGIN}/"),
            &ask
        ));
        assert!(!allows_agent_message(&agent, &agent, &ask));
        let rpc = UiToHost::AgentRpc {
            request_id: "rpc_1".into(),
            payload_json: "{}".into(),
        };
        assert!(!allows_agent_message(UI_ORIGIN, UI_ORIGIN, &rpc));
        assert!(allows_agent_message(&agent, &agent, &rpc));
    }

    #[test]
    fn decode_ui_message_supports_object_and_stringified_json() {
        let obj = r#"{"type":"query_changed","query":"budget"}"#;
        assert_eq!(
            decode_ui_message(obj).unwrap(),
            UiToHost::QueryChanged {
                query: "budget".to_string(),
                scope_stack: Vec::new(),
                mode: None,
                query_gen: 0,
            }
        );

        let stringified = serde_json::to_string(obj).unwrap();
        assert_eq!(
            decode_ui_message(&stringified).unwrap(),
            UiToHost::QueryChanged {
                query: "budget".to_string(),
                scope_stack: Vec::new(),
                mode: None,
                query_gen: 0,
            }
        );
    }

    #[test]
    fn lazy_virtual_gateway_serves_cached_pdf_pages_and_blocks_traversal() {
        let mut reg = PreviewResourceRegistry::new();
        reg.set_active_pdf(
            "pdf-test1".to_string(),
            crate::preview::PdfSourceBacking::Bytes(std::sync::Arc::new(b"%PDF-1.4".to_vec())),
            5,
            vec![(1, vec![0x89, 0x50, 0x4E, 0x47])],
        );
        let shared = std::sync::Arc::new(std::sync::Mutex::new(reg));

        let hit = resolve_virtual_request_lazy(
            &format!("{PREVIEW_ORIGIN}/pdf-page/pdf-test1/1"),
            None,
            &shared,
        );
        assert_eq!(hit.status, 200);
        assert_eq!(hit.body, vec![0x89, 0x50, 0x4E, 0x47]);
        assert!(hit.headers.contains("Cache-Control: private, max-age=300"));
        assert!(hit.headers.contains("Access-Control-Allow-Origin: *"));

        let missing_tok = resolve_virtual_request_lazy(
            &format!("{PREVIEW_ORIGIN}/pdf-page/wrong/1"),
            None,
            &shared,
        );
        assert_eq!(missing_tok.status, 404);

        let oob_page = resolve_virtual_request_lazy(
            &format!("{PREVIEW_ORIGIN}/pdf-page/pdf-test1/9"),
            None,
            &shared,
        );
        assert_eq!(oob_page.status, 404);

        let traversal =
            resolve_virtual_request_lazy(&format!("{PREVIEW_ORIGIN}/pdf-page/../1"), None, &shared);
        assert_eq!(traversal.status, 404);

        let external = resolve_virtual_request_lazy(
            "https://evil.invalid/pdf-page/pdf-test1/1",
            None,
            &shared,
        );
        assert_eq!(external.status, 403);

        // UI_ORIGIN assets must resolve without acquiring the preview registry mutex.
        let _held_guard = shared.lock().unwrap();
        let ui_resp =
            resolve_virtual_request_lazy(&format!("{UI_ORIGIN}/index.html"), None, &shared);
        assert_eq!(ui_resp.status, 200);
        assert!(!ui_resp.body.is_empty());
    }

    #[test]
    fn virtual_icon_endpoint_serves_cached_png_survives_preview_clear_and_blocks_traversal() {
        let png = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let mut reg = PreviewResourceRegistry::new();
        let icon_url = reg.register_icon("app:notepad", png.clone());
        assert!(icon_url.starts_with(&format!("{PREVIEW_ORIGIN}/icon/")));

        // Clearing active preview documents must NOT evict cached icons.
        reg.insert(
            "doc/temp".to_string(),
            "text/html".to_string(),
            b"<p>hi</p>".to_vec(),
        );
        reg.clear();
        assert!(reg.get("doc/temp").is_none());

        let shared = std::sync::Arc::new(std::sync::Mutex::new(reg));
        let hit = resolve_virtual_request_lazy(&icon_url, None, &shared);
        assert_eq!(hit.status, 200);
        assert_eq!(hit.body, png);
        assert!(hit.headers.contains("Content-Type: image/png"));
        assert!(hit.headers.contains("Cache-Control: private, max-age=300"));

        let missing = resolve_virtual_request_lazy(
            &format!("{PREVIEW_ORIGIN}/icon/nonexistent"),
            None,
            &shared,
        );
        assert_eq!(missing.status, 404);

        let traversal = resolve_virtual_request_lazy(
            &format!("{PREVIEW_ORIGIN}/icon/../secret"),
            None,
            &shared,
        );
        assert_eq!(traversal.status, 404);
    }

    #[test]
    fn zero_copy_range_response_borrows_directly_from_registry_buffer() {
        let mut reg = PreviewResourceRegistry::new();
        let media = (0u8..=255u8).collect::<Vec<u8>>();
        reg.insert("vid/sample".to_string(), "video/mp4".to_string(), media);
        let (_, stored_slice) = reg.get("vid/sample").expect("stored media");
        let stored_ptr = stored_slice.as_ptr();

        // Partial Range response borrows `&bytes[10..=25]` directly (same pointer address, zero .to_vec()).
        let (status, headers, slice_ptr, slice_len) = with_virtual_response_slice(
            &format!("{PREVIEW_ORIGIN}/vid/sample"),
            Some("bytes=10-25"),
            &reg,
            |status, _reason, headers, body| {
                let s = body.expect("range slice");
                (status, headers.to_string(), s.as_ptr(), s.len())
            },
        );
        assert_eq!(status, 206);
        assert_eq!(slice_len, 16);
        assert_eq!(slice_ptr, unsafe { stored_ptr.add(10) });
        assert!(headers.contains("Content-Range: bytes 10-25/256"));
        assert!(headers.contains("Content-Length: 16"));

        // Full 200 response also borrows directly without copying.
        let (full_status, full_ptr, full_len) = with_virtual_response_slice(
            &format!("{PREVIEW_ORIGIN}/vid/sample"),
            None,
            &reg,
            |status, _reason, _headers, body| {
                let s = body.expect("full slice");
                (status, s.as_ptr(), s.len())
            },
        );
        assert_eq!(full_status, 200);
        assert_eq!(full_len, 256);
        assert_eq!(full_ptr, stored_ptr);
    }

    #[test]
    fn resident_file_registry_streams_clipboard_image_on_demand_without_eager_buffer() {
        let raw_dir =
            std::env::temp_dir().join(format!("lumen-win-resident-cb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&raw_dir);
        std::fs::create_dir_all(&raw_dir).unwrap();
        let dir = std::fs::canonicalize(&raw_dir).unwrap_or(raw_dir);
        let img_path = dir.join("cb-shot.png");
        let png = crate::clipboard::encode_png_rgba(2, 2, &[0xAB; 16]).unwrap();
        std::fs::write(&img_path, &png).unwrap();

        let mut reg = PreviewResourceRegistry::new();
        reg.register_resident_file(
            "res/cb-shot1".to_string(),
            "image/png".to_string(),
            img_path.clone(),
            1024 * 1024,
        );
        // Zero eager memory consumption in PreviewResourceRegistry::entries.
        assert_eq!(reg.total_bytes(), 0);
        assert!(reg.get("res/cb-shot1").is_none());
        assert!(reg.has_entry_or_resident_file("res/cb-shot1"));

        let shared = std::sync::Arc::new(std::sync::Mutex::new(reg));
        let resp =
            resolve_virtual_request_lazy(&format!("{PREVIEW_ORIGIN}/res/cb-shot1"), None, &shared);
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body, png);
        assert!(resp.headers.contains("Content-Type: image/png"));

        // Range request on resident file streams the exact byte slice.
        let partial = resolve_virtual_request_lazy(
            &format!("{PREVIEW_ORIGIN}/res/cb-shot1"),
            Some("bytes=0-7"),
            &shared,
        );
        assert_eq!(partial.status, 206);
        assert_eq!(partial.body, &png[..8]);

        #[cfg(unix)]
        {
            let link_path = dir.join("symlink-shot.png");
            std::os::unix::fs::symlink(&img_path, &link_path).unwrap();
            shared.lock().unwrap().register_resident_file(
                "res/cb-symlink".to_string(),
                "image/png".to_string(),
                link_path,
                1024 * 1024,
            );
            let denied = resolve_virtual_request_lazy(
                &format!("{PREVIEW_ORIGIN}/res/cb-symlink"),
                None,
                &shared,
            );
            assert_eq!(denied.status, 404);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_browser_arguments_disables_background_bloat_without_unsafe_switches() {
        let args = default_browser_arguments();
        for required in [
            "--disable-background-networking",
            "--disable-component-update",
            "--disable-sync",
            "--disable-default-apps",
            "--disable-extensions",
            "--disable-domain-reliability",
            "--disable-speech-api",
            "--disk-cache-size=1048576",
            "--media-cache-size=1048576",
            "--renderer-process-limit=2",
            "SpareRendererForSitePerProcess",
            "BackForwardCache",
        ] {
            assert!(
                args.contains(required),
                "expected WebView2 browser args to contain {required:?}: {args}"
            );
        }
        for forbidden in [
            "--single-process",
            "--in-process-gpu",
            "--disable-gpu",
            "--disable-web-security",
            "--disable-background-timer-throttling",
        ] {
            assert!(
                !args.contains(forbidden),
                "WebView2 browser args must NOT contain {forbidden:?}: {args}"
            );
        }
    }

    fn hidden_main_snapshot() -> WindowsVisibilitySnapshot {
        WindowsVisibilitySnapshot {
            main_visible: false,
            main_exists: true,
            ..WindowsVisibilitySnapshot::default()
        }
    }

    #[test]
    fn idle_lifecycle_keeps_rapid_rewakes_warm_and_suspends_after_idle_delay() {
        let mut lc = WebViewIdleLifecycle::new();
        let wake0 = lc.on_main_shown();
        assert!(wake0.cancel_idle_timer);
        assert!(!wake0.resume_main);
        assert!(wake0.restore_normal_memory);
        assert_eq!(lc.state(), MainWebViewIdleState::Visible);

        // Hide -> immediate re-wake (<8s) stays warm without needing Resume().
        let hide1 = lc.on_main_hidden();
        assert!(hide1.set_low_memory);
        assert_eq!(hide1.arm_idle_timer_ms, Some(MAIN_IDLE_SUSPEND_DELAY_MS));
        assert_eq!(lc.state(), MainWebViewIdleState::HiddenWarm);

        let rapid_wake = lc.on_main_shown();
        assert!(rapid_wake.cancel_idle_timer);
        assert!(!rapid_wake.resume_main);
        assert!(rapid_wake.restore_normal_memory);

        // Hide -> 8s idle timer triggers TrySuspend first without trimming yet.
        let _ = lc.on_main_hidden();
        let snap = hidden_main_snapshot();
        let timer_actions = lc.on_idle_timer(snap);
        assert!(timer_actions.try_suspend_main);
        assert!(timer_actions.clear_preview_buffers);
        assert!(!timer_actions.trim_webview_working_sets);
        assert_eq!(lc.state(), MainWebViewIdleState::Suspending { attempt: 1 });

        // Once TrySuspend settles true, working sets trim exactly once.
        let done = lc.on_try_suspend_completed(true, snap);
        assert!(!done.resume_main_immediately);
        assert!(done.trim_webview_working_sets);
        assert_eq!(done.rearm_timer_ms, None);
        assert_eq!(
            lc.state(),
            MainWebViewIdleState::Suspended {
                working_set_trimmed: true
            }
        );

        // Subsequent hide/timer passes while already suspended must not reset or re-trim.
        let redundant_hide = lc.on_main_hidden();
        assert!(!redundant_hide.set_low_memory);
        assert_eq!(redundant_hide.arm_idle_timer_ms, None);
        let redundant_timer = lc.on_idle_timer(snap);
        assert!(!redundant_timer.try_suspend_main);
        assert!(!redundant_timer.trim_webview_working_sets);

        // Waking after suspend requests explicit Resume() and restores normal memory target.
        let wake_after = lc.on_main_shown();
        assert!(wake_after.cancel_idle_timer);
        assert!(wake_after.resume_main);
        assert!(wake_after.restore_normal_memory);
        assert_eq!(lc.state(), MainWebViewIdleState::Visible);
    }

    #[test]
    fn idle_lifecycle_suppresses_hidden_ipc_and_recovers_on_show() {
        let mut lc = WebViewIdleLifecycle::new();
        assert!(!lc.can_deliver_main_ipc());
        assert!(lc.is_main_dirty());

        let wake = lc.on_main_shown();
        assert!(wake.had_dirty_state);
        assert!(!lc.is_main_dirty());
        assert!(lc.can_deliver_main_ipc());

        // HiddenWarm, Suspending, and Suspended all block main IPC and record dirty state.
        let _ = lc.on_main_hidden();
        assert!(!lc.can_deliver_main_ipc());
        assert!(lc.is_main_dirty());

        let _ = lc.on_idle_timer(hidden_main_snapshot());
        assert!(!lc.can_deliver_main_ipc());
        let _ = lc.on_try_suspend_completed(true, hidden_main_snapshot());
        assert!(!lc.can_deliver_main_ipc());

        let wake2 = lc.on_main_shown();
        assert!(wake2.had_dirty_state);
        assert!(!lc.is_main_dirty());
        assert!(lc.can_deliver_main_ipc());
    }

    #[test]
    fn idle_lifecycle_retries_transient_suspend_failure_with_bounded_cap() {
        let mut lc = WebViewIdleLifecycle::new();
        let snap = hidden_main_snapshot();

        // Attempt 1 fails -> retry scheduled.
        let a1 = lc.on_idle_timer(snap);
        assert!(a1.try_suspend_main);
        assert_eq!(lc.state(), MainWebViewIdleState::Suspending { attempt: 1 });
        let c1 = lc.on_try_suspend_completed(false, snap);
        assert_eq!(c1.rearm_timer_ms, Some(SUSPEND_RETRY_DELAY_MS));
        assert!(!c1.trim_webview_working_sets);

        // Attempt 2 fails -> retry scheduled.
        let a2 = lc.on_idle_timer(snap);
        assert!(a2.try_suspend_main);
        assert_eq!(lc.state(), MainWebViewIdleState::Suspending { attempt: 2 });
        let c2 = lc.on_try_suspend_completed(false, snap);
        assert_eq!(c2.rearm_timer_ms, Some(SUSPEND_RETRY_DELAY_MS));
        assert!(!c2.trim_webview_working_sets);

        // Attempt 3 fails -> SuspendExhausted, one-shot trim, no infinite timer polling.
        let a3 = lc.on_idle_timer(snap);
        assert!(a3.try_suspend_main);
        assert_eq!(lc.state(), MainWebViewIdleState::Suspending { attempt: 3 });
        let c3 = lc.on_try_suspend_completed(false, snap);
        assert_eq!(c3.rearm_timer_ms, None);
        assert!(c3.trim_webview_working_sets);
        assert_eq!(
            lc.state(),
            MainWebViewIdleState::SuspendExhausted {
                working_set_trimmed: true
            }
        );

        let after_hide = lc.on_main_hidden();
        assert_eq!(after_hide.arm_idle_timer_ms, None);
        let after_timer = lc.on_idle_timer(snap);
        assert!(!after_timer.try_suspend_main);
        assert!(!after_timer.trim_webview_working_sets);
    }

    #[test]
    fn idle_lifecycle_handles_hotkey_wake_racing_inflight_try_suspend() {
        let mut lc = WebViewIdleLifecycle::new();
        let snap = hidden_main_snapshot();
        let _ = lc.on_idle_timer(snap);
        assert_eq!(lc.state(), MainWebViewIdleState::Suspending { attempt: 1 });

        // User wakes the launcher before the async TrySuspend callback fires.
        let wake = lc.on_main_shown();
        assert!(wake.resume_main);
        assert_eq!(lc.state(), MainWebViewIdleState::Visible);

        let late_ok = lc.on_try_suspend_completed(
            true,
            WindowsVisibilitySnapshot {
                main_visible: true,
                main_exists: true,
                ..WindowsVisibilitySnapshot::default()
            },
        );
        assert!(late_ok.resume_main_immediately);
        assert!(!late_ok.trim_webview_working_sets);
        assert_eq!(late_ok.rearm_timer_ms, None);
        assert_eq!(lc.state(), MainWebViewIdleState::Visible);
    }

    #[test]
    fn idle_lifecycle_releases_hidden_auxiliary_webviews_and_respects_active_agent_runs() {
        let mut lc = WebViewIdleLifecycle::new();
        let _ = lc.on_idle_timer(hidden_main_snapshot());

        // Active Agent run blocks both Agent release and working-set trim.
        let active_agent_snap = WindowsVisibilitySnapshot {
            main_visible: false,
            main_exists: true,
            settings_visible: false,
            settings_has_webview: true,
            floating_visible: false,
            floating_has_webview: true,
            agent_visible: false,
            agent_has_webview: true,
            agent_has_active_run: true,
        };
        let done_active = lc.on_try_suspend_completed(true, active_agent_snap);
        assert!(!done_active.trim_webview_working_sets);
        assert_eq!(
            lc.state(),
            MainWebViewIdleState::Suspended {
                working_set_trimmed: false
            }
        );

        let actions_active = lc.on_idle_timer(active_agent_snap);
        assert!(actions_active.release_settings_webview);
        assert!(actions_active.release_floating_webview);
        assert!(!actions_active.release_agent_webview);
        assert!(!actions_active.trim_webview_working_sets);

        // Once the Agent run completes, hidden Agent releases and shared process group trims once.
        let idle_snap = WindowsVisibilitySnapshot {
            main_visible: false,
            main_exists: true,
            settings_visible: false,
            settings_has_webview: false,
            floating_visible: false,
            floating_has_webview: false,
            agent_visible: false,
            agent_has_webview: true,
            agent_has_active_run: false,
        };
        let actions_idle = lc.on_idle_timer(idle_snap);
        assert!(actions_idle.release_agent_webview);
        assert!(actions_idle.trim_webview_working_sets);
        assert_eq!(
            lc.state(),
            MainWebViewIdleState::Suspended {
                working_set_trimmed: true
            }
        );

        // Opening then closing Settings while main is suspended re-enables one-shot trim.
        lc.on_aux_window_shown();
        assert_eq!(
            lc.state(),
            MainWebViewIdleState::Suspended {
                working_set_trimmed: false
            }
        );
        assert_eq!(
            lc.on_aux_window_hidden(true),
            Some(MAIN_IDLE_SUSPEND_DELAY_MS)
        );
        let re_close = lc.on_idle_timer(WindowsVisibilitySnapshot {
            main_visible: false,
            main_exists: true,
            settings_visible: false,
            settings_has_webview: true,
            ..WindowsVisibilitySnapshot::default()
        });
        assert!(re_close.release_settings_webview);
        assert!(re_close.trim_webview_working_sets);

        // Background (`--hidden`) startup with only Settings opened then closed also trims once.
        let mut bg_lc = WebViewIdleLifecycle::new();
        let bg_snap = WindowsVisibilitySnapshot {
            main_visible: false,
            main_exists: false,
            settings_visible: false,
            settings_has_webview: true,
            ..WindowsVisibilitySnapshot::default()
        };
        assert_eq!(
            bg_lc.on_aux_window_hidden(true),
            Some(MAIN_IDLE_SUSPEND_DELAY_MS)
        );
        let bg_first = bg_lc.on_idle_timer(bg_snap);
        assert!(bg_first.release_settings_webview);
        assert!(bg_first.trim_webview_working_sets);
        let bg_second = bg_lc.on_idle_timer(bg_snap);
        assert!(!bg_second.trim_webview_working_sets);
    }

    fn bg_empty_snapshot() -> WindowsVisibilitySnapshot {
        WindowsVisibilitySnapshot {
            main_visible: false,
            main_exists: false,
            ..WindowsVisibilitySnapshot::default()
        }
    }

    #[test]
    fn prewarm_scheduling_respects_background_mode_dedup_and_busy_retries() {
        let mut lc = WebViewIdleLifecycle::new();
        // Normal foreground launch skips idle prewarm wait.
        assert_eq!(lc.schedule_prewarm(false, bg_empty_snapshot(), false), None);
        assert_eq!(lc.prewarm_status(), PrewarmStatus::NotStarted);

        // Background launch schedules once; duplicate calls are no-ops.
        assert_eq!(
            lc.schedule_prewarm(true, bg_empty_snapshot(), false),
            Some(PREWARM_INITIAL_DELAY_MS)
        );
        assert_eq!(lc.schedule_prewarm(true, bg_empty_snapshot(), false), None);
        assert_eq!(lc.prewarm_status(), PrewarmStatus::Scheduled { attempt: 1 });

        // Active user input (<2s idle) defers up to PREWARM_MAX_ATTEMPTS, then cancels.
        assert_eq!(
            lc.on_prewarm_timer(bg_empty_snapshot(), 500, false, false),
            PrewarmTimerAction::Reschedule {
                delay_ms: PREWARM_RETRY_DELAY_MS
            }
        );
        assert_eq!(
            lc.on_prewarm_timer(bg_empty_snapshot(), 1_999, false, false),
            PrewarmTimerAction::Reschedule {
                delay_ms: PREWARM_RETRY_DELAY_MS
            }
        );
        assert_eq!(
            lc.on_prewarm_timer(bg_empty_snapshot(), 0, false, false),
            PrewarmTimerAction::Cancel
        );
        assert_eq!(lc.prewarm_status(), PrewarmStatus::Cancelled);

        // Idle user on fresh lifecycle starts async prewarm with generation >= 1.
        let mut lc_idle = WebViewIdleLifecycle::new();
        assert_eq!(
            lc_idle.schedule_prewarm(true, bg_empty_snapshot(), false),
            Some(PREWARM_INITIAL_DELAY_MS)
        );
        let start =
            lc_idle.on_prewarm_timer(bg_empty_snapshot(), PREWARM_USER_IDLE_MS, false, false);
        let generation = match start {
            PrewarmTimerAction::Start { generation } => generation,
            other => panic!("expected Start, got {other:?}"),
        };
        assert!(generation >= 1);
        assert_eq!(lc_idle.classify_wake_start(false), WakeStartMode::Prewarmed);
    }

    #[test]
    fn prewarm_hotkey_preemption_and_duplicate_hotkey_reuse_single_inflight_task() {
        let mut lc = WebViewIdleLifecycle::new();
        let _ = lc.schedule_prewarm(true, bg_empty_snapshot(), false);
        let PrewarmTimerAction::Start { generation } =
            lc.on_prewarm_timer(bg_empty_snapshot(), PREWARM_USER_IDLE_MS, false, false)
        else {
            panic!("expected prewarm start");
        };

        // First hotkey promotes the in-flight prewarm instead of creating a second controller.
        assert_eq!(
            lc.on_wake_requested(false, WakeTriggerKind::Search),
            WakeInitAction::PromoteInFlight {
                generation,
                wake_kind: WakeTriggerKind::Search
            }
        );
        assert!(lc.has_promoted_init());

        // Switching to clipboard while still creating updates the promoted wake kind in place.
        assert_eq!(
            lc.on_wake_requested(false, WakeTriggerKind::Clipboard),
            WakeInitAction::PromoteInFlight {
                generation,
                wake_kind: WakeTriggerKind::Clipboard
            }
        );

        // Pressing the same hotkey again cancels the pending show while keeping creation single.
        assert_eq!(
            lc.on_wake_requested(false, WakeTriggerKind::Clipboard),
            WakeInitAction::CancelPendingShow
        );
        assert!(!lc.has_promoted_init());
        assert!(lc.matches_inflight_generation(generation));

        // Finishing unpromoted prewarm grants a single 60s hot residency and marks state dirty.
        assert_eq!(
            lc.on_async_init_finished(generation, true, false, false),
            AsyncInitCompletion::HiddenReadyHotResidency {
                timer_ms: PREWARM_HOT_RESIDENCY_MS
            }
        );
        assert!(lc.prewarm_hot_residency_active());
        assert!(lc.is_main_dirty());
        assert_eq!(lc.classify_wake_start(true), WakeStartMode::Prewarmed);

        // First show clears hot-residency flag; subsequent hide returns to normal 8s suspend delay.
        let wake = lc.on_main_shown();
        assert!(wake.had_dirty_state);
        assert!(!lc.prewarm_hot_residency_active());
        let hide = lc.on_main_hidden();
        assert_eq!(hide.arm_idle_timer_ms, Some(MAIN_IDLE_SUSPEND_DELAY_MS));
        assert_eq!(lc.classify_wake_start(true), WakeStartMode::Warm);
    }

    #[test]
    fn prewarm_failure_degrades_silently_and_promoted_wake_allows_one_controlled_retry() {
        let mut lc = WebViewIdleLifecycle::new();
        let _ = lc.schedule_prewarm(true, bg_empty_snapshot(), false);
        let PrewarmTimerAction::Start { generation } =
            lc.on_prewarm_timer(bg_empty_snapshot(), PREWARM_USER_IDLE_MS, false, false)
        else {
            panic!("expected prewarm start");
        };

        // Background failure degrades silently without disturbing the user.
        assert_eq!(
            lc.on_async_init_finished(generation, false, false, false),
            AsyncInitCompletion::PrewarmFailedSilent
        );
        assert_eq!(lc.prewarm_status(), PrewarmStatus::Failed);
        assert_eq!(lc.classify_wake_start(false), WakeStartMode::Cold);

        // Promoted prewarm failure allows exactly one controlled retry.
        let mut lc2 = WebViewIdleLifecycle::new();
        let _ = lc2.schedule_prewarm(true, bg_empty_snapshot(), false);
        let PrewarmTimerAction::Start { generation: gen2 } =
            lc2.on_prewarm_timer(bg_empty_snapshot(), PREWARM_USER_IDLE_MS, false, false)
        else {
            panic!("expected prewarm start");
        };
        assert_eq!(
            lc2.on_wake_requested(false, WakeTriggerKind::Search),
            WakeInitAction::PromoteInFlight {
                generation: gen2,
                wake_kind: WakeTriggerKind::Search
            }
        );
        assert_eq!(
            lc2.on_async_init_finished(gen2, false, false, false),
            AsyncInitCompletion::ShowFailed {
                wake_kind: WakeTriggerKind::Search,
                allow_controlled_retry: true
            }
        );

        // Direct foreground async init failure does not loop retries.
        let WakeInitAction::StartForegroundAsync {
            generation: gen3, ..
        } = lc2.on_wake_requested(false, WakeTriggerKind::Search)
        else {
            panic!("expected foreground async start");
        };
        assert_eq!(
            lc2.on_async_init_finished(gen3, false, false, false),
            AsyncInitCompletion::ShowFailed {
                wake_kind: WakeTriggerKind::Search,
                allow_controlled_retry: false
            }
        );
    }

    #[test]
    fn prewarm_discards_shutdown_and_stale_callbacks_and_honors_low_memory() {
        // Low memory skips unstarted prewarm and cancels timer.
        let mut lc_mem = WebViewIdleLifecycle::new();
        assert_eq!(
            lc_mem.schedule_prewarm(true, bg_empty_snapshot(), false),
            Some(PREWARM_INITIAL_DELAY_MS)
        );
        assert_eq!(
            lc_mem.on_low_memory(bg_empty_snapshot()),
            LowMemoryPlan {
                cancel_prewarm_timer: true,
                set_low_memory: false,
                trigger_suspend_now: false
            }
        );
        assert_eq!(lc_mem.prewarm_status(), PrewarmStatus::SkippedLowMemory);
        assert_eq!(
            lc_mem.on_prewarm_timer(bg_empty_snapshot(), PREWARM_USER_IDLE_MS, false, false),
            PrewarmTimerAction::Noop
        );

        // Low memory on hidden warm instance immediately lowers memory and enters existing suspend path.
        let mut lc_hidden = WebViewIdleLifecycle::new();
        assert_eq!(
            lc_hidden.on_low_memory(hidden_main_snapshot()),
            LowMemoryPlan {
                cancel_prewarm_timer: false,
                set_low_memory: true,
                trigger_suspend_now: true
            }
        );
        let actions = lc_hidden.on_idle_timer(hidden_main_snapshot());
        assert!(actions.try_suspend_main);

        // In-flight prewarm finishing during low memory skips 60s hot residency.
        let mut lc_race = WebViewIdleLifecycle::new();
        let _ = lc_race.schedule_prewarm(true, bg_empty_snapshot(), false);
        let PrewarmTimerAction::Start { generation } =
            lc_race.on_prewarm_timer(bg_empty_snapshot(), PREWARM_USER_IDLE_MS, false, false)
        else {
            panic!("expected prewarm start");
        };
        assert_eq!(
            lc_race.on_async_init_finished(generation.wrapping_add(99), true, false, false),
            AsyncInitCompletion::Discard
        );
        assert_eq!(
            lc_race.on_async_init_finished(generation, true, false, true),
            AsyncInitCompletion::HiddenReadyLowMemory
        );

        // Shutdown discards late completion cleanly.
        let mut lc_shut = WebViewIdleLifecycle::new();
        let _ = lc_shut.schedule_prewarm(true, bg_empty_snapshot(), false);
        let PrewarmTimerAction::Start { generation: gs } =
            lc_shut.on_prewarm_timer(bg_empty_snapshot(), PREWARM_USER_IDLE_MS, false, false)
        else {
            panic!("expected prewarm start");
        };
        lc_shut.on_shutdown();
        assert_eq!(
            lc_shut.on_async_init_finished(gs, true, true, false),
            AsyncInitCompletion::Discard
        );

        // Prewarmed instance that later enters suspend classifies next wake as Resumed.
        let mut lc_susp = WebViewIdleLifecycle::new();
        let _ = lc_susp.schedule_prewarm(true, bg_empty_snapshot(), false);
        let PrewarmTimerAction::Start { generation: gp } =
            lc_susp.on_prewarm_timer(bg_empty_snapshot(), PREWARM_USER_IDLE_MS, false, false)
        else {
            panic!("expected prewarm start");
        };
        let _ = lc_susp.on_async_init_finished(gp, true, false, false);
        assert_eq!(lc_susp.classify_wake_start(true), WakeStartMode::Prewarmed);
        let _ = lc_susp.on_idle_timer(hidden_main_snapshot());
        let _ = lc_susp.on_try_suspend_completed(true, hidden_main_snapshot());
        assert_eq!(lc_susp.classify_wake_start(true), WakeStartMode::Resumed);
    }

    #[test]
    fn wake_telemetry_ring_buffer_aggregates_percentiles_and_rejects_stale_receipts() {
        let mut tel = WakeTelemetry::with_capacity(4);
        let base = std::time::Instant::now();

        // Unknown receipt is ignored.
        assert!(!tel.record_ui_receipt(99, base, Some(100), Some(200), Some(16_000), 3));
        assert!(tel.is_empty());

        for i in 1..=6u64 {
            let id = tel.begin_wake(
                if i % 2 == 0 {
                    WakeStartMode::Warm
                } else {
                    WakeStartMode::Prewarmed
                },
                WakeTriggerKind::Search,
                base,
            );
            tel.record_hwnd_visible(id, base + std::time::Duration::from_millis(i * 2));
            tel.record_host_state_sent(id, base + std::time::Duration::from_millis(i * 3));
            // Stale wake_id is rejected without evicting pending.
            assert!(!tel.record_ui_receipt(id - 1, base, Some(1), Some(1), Some(1), 0));
            assert!(tel.record_ui_receipt(
                id,
                base + std::time::Duration::from_millis(i * 10),
                Some((i * 1_000) as u32),
                Some((i * 1_500) as u32),
                Some((i * 16_000) as u32),
                i as usize,
            ));
            // Duplicate receipt for already-committed wake_id is ignored.
            assert!(!tel.record_ui_receipt(id, base, Some(1), Some(1), Some(1), 0));
        }

        // Fixed capacity keeps only the latest 4 samples (wake_id 3, 4, 5, 6).
        assert_eq!(tel.len(), 4);
        let ids: Vec<u64> = tel.samples().iter().map(|s| s.wake_id).collect();
        assert_eq!(ids, vec![3, 4, 5, 6]);

        let overall = tel.summary(None, None);
        assert_eq!(overall.total_samples, 4);
        assert_eq!(overall.hwnd_visible.p50_us, 8_000);
        assert_eq!(overall.hwnd_visible.p95_us, 12_000);
        assert_eq!(overall.hwnd_visible.p99_us, 12_000);
        assert_eq!(overall.js_first_frame_proxy.p50_us, 64_000);
        assert_eq!(overall.js_first_frame_proxy.p99_us, 96_000);

        let warm_only = tel.summary(Some(WakeStartMode::Warm), Some(WakeTriggerKind::Search));
        assert_eq!(warm_only.total_samples, 2);
        assert_eq!(warm_only.js_input_ready.p50_us, 4_000);
        assert_eq!(warm_only.js_input_ready.p99_us, 6_000);

        let clip_only = tel.summary(None, Some(WakeTriggerKind::Clipboard));
        assert_eq!(clip_only.total_samples, 0);
        assert_eq!(clip_only.hwnd_visible.count, 0);
    }

    #[test]
    fn resolve_virtual_request_serves_registered_preview_png_asset() {
        let mut png = Vec::from(b"\x89PNG\r\n\x1a\n".as_slice());
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&1920u32.to_be_bytes());
        png.extend_from_slice(&1080u32.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);

        let dir = std::env::temp_dir().join(format!(
            "lumen-win-webview-preview-img-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
        let png_path = dir.join("wide.png");
        std::fs::write(&png_path, &png).unwrap();

        let mut reg = PreviewResourceRegistry::new();
        let crate::preview::PreviewOutcome::Ready(payload) =
            crate::preview::render_preview(&png_path, None, &mut reg, 0)
        else {
            panic!("expected ready PNG preview");
        };
        let html = String::from_utf8(
            reg.get(&format!("doc/{}", payload.token))
                .unwrap()
                .1
                .to_vec(),
        )
        .unwrap();
        let prefix = format!("src=\"{PREVIEW_ORIGIN}/preview/");
        let start = html.find(&prefix).expect("preview image URL");
        let img_token = html[start + prefix.len()..].split('"').next().unwrap();

        let resolved =
            resolve_virtual_request(&format!("{PREVIEW_ORIGIN}/preview/{img_token}"), &reg);
        assert_eq!(resolved.status, 200);
        assert_eq!(resolved.body, png);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn resolve_virtual_request_lazy_serves_multipage_pdf_pages() {
        let objs = [
            "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n",
            "2 0 obj\n<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>\nendobj\n",
            "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 240 360] >>\nendobj\n",
            "4 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 360 240] >>\nendobj\n",
        ];
        let mut pdf_bytes = Vec::from(b"%PDF-1.4\n".as_slice());
        let mut offsets = Vec::with_capacity(objs.len());
        for obj in objs {
            offsets.push(pdf_bytes.len());
            pdf_bytes.extend_from_slice(obj.as_bytes());
        }
        let xref_pos = pdf_bytes.len();
        pdf_bytes.extend_from_slice(b"xref\n0 5\n0000000000 65535 f \n");
        for off in offsets {
            pdf_bytes.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf_bytes.extend_from_slice(
            format!("trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n")
                .as_bytes(),
        );

        let dir = std::env::temp_dir().join(format!(
            "lumen-win-webview-preview-pdf-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let dir = std::fs::canonicalize(&dir).unwrap_or(dir);
        let pdf_path = dir.join("two-page.pdf");
        std::fs::write(&pdf_path, &pdf_bytes).unwrap();

        let mut reg = PreviewResourceRegistry::new();
        let crate::preview::PreviewOutcome::Ready(payload) =
            crate::preview::render_preview_with_options(
                &pdf_path, None, &mut reg, 0, 1, "zh-CN", None,
            )
        else {
            panic!("expected ready multi-page PDF payload");
        };
        let html = String::from_utf8(
            reg.get(&format!("doc/{}", payload.token))
                .unwrap()
                .1
                .to_vec(),
        )
        .unwrap();
        let needle = "/pdf-page/";
        let start = html.find(needle).unwrap() + needle.len();
        let tok_end = html[start..].find('/').unwrap();
        let page1_url = format!(
            "{PREVIEW_ORIGIN}/pdf-page/{}/1",
            &html[start..start + tok_end]
        );
        let page2_url = page1_url.replace("/1", "/2");
        let page99_url = page1_url.replace("/1", "/99");

        let reg_arc = std::sync::Arc::new(std::sync::Mutex::new(reg));
        let p1 = resolve_virtual_request_lazy(&page1_url, None, &reg_arc);
        assert_eq!(p1.status, 200);
        assert!(p1.body.starts_with(b"\x89PNG\r\n\x1a\n"));
        let p2 = resolve_virtual_request_lazy(&page2_url, None, &reg_arc);
        assert_eq!(p2.status, 200);
        assert!(p2.body.starts_with(b"\x89PNG\r\n\x1a\n"));
        let p99 = resolve_virtual_request_lazy(&page99_url, None, &reg_arc);
        assert_eq!(p99.status, 404);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
