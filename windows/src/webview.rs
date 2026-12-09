//! WebView2 host embedding, virtual origin mapping, and navigation lockdown.

use crate::preview::{PreviewResourceRegistry, is_allowed_webview_url};
use crate::protocol::UiToHost;
use anyhow::Result;
use std::path::{Path, PathBuf};

/// Virtual HTTPS origin serving the embedded launcher UI bundle.
pub const UI_ORIGIN: &str = "https://lumen-ui.invalid";

/// Virtual HTTPS origin serving sanitized local document previews.
pub const PREVIEW_ORIGIN: &str = "https://lumen-local.invalid";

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

/// Resolves a WebView2 request, including lock-free UI_ORIGIN assets and lazy per-page PDF rasterization outside the mutex.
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

#[cfg(windows)]
fn apply_transparent_background(
    controller: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller,
    transparent: bool,
) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_COLOR, ICoreWebView2Controller2,
    };
    use windows::core::Interface;

    if let Ok(controller2) = controller.cast::<ICoreWebView2Controller2>() {
        let color = if transparent {
            COREWEBVIEW2_COLOR {
                A: 0,
                R: 0,
                G: 0,
                B: 0,
            }
        } else {
            COREWEBVIEW2_COLOR {
                A: 255,
                R: 28,
                G: 27,
                B: 24,
            }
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

/// Verifies WebView2 runtime availability and environment creation without opening UI.
pub fn probe_environment(user_data_dir: &Path) -> Result<String> {
    #[cfg(windows)]
    {
        use std::cell::RefCell;
        use std::rc::Rc;
        use webview2_com::CreateCoreWebView2EnvironmentCompletedHandler;
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2Environment,
            ICoreWebView2EnvironmentOptions,
        };
        use windows::core::{HSTRING, PCWSTR};

        let version = available_runtime_version()
            .ok_or_else(|| anyhow::anyhow!("Microsoft Edge WebView2 runtime not found"))?;
        std::fs::create_dir_all(user_data_dir)?;

        let user_data_wide = HSTRING::from(user_data_dir.as_os_str());
        let env_slot: Rc<RefCell<Option<ICoreWebView2Environment>>> = Rc::new(RefCell::new(None));
        let env_slot_cb = Rc::clone(&env_slot);

        CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
            Box::new(move |handler| unsafe {
                CreateCoreWebView2EnvironmentWithOptions(
                    PCWSTR::null(),
                    &user_data_wide,
                    None::<&ICoreWebView2EnvironmentOptions>,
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
            ICoreWebView2EnvironmentOptions,
        };
        use windows::core::{HSTRING, PCWSTR};

        std::fs::create_dir_all(user_data_dir)?;
        let user_data_wide = HSTRING::from(user_data_dir.as_os_str());
        let env_slot: Rc<RefCell<Option<ICoreWebView2Environment>>> = Rc::new(RefCell::new(None));
        let env_slot_cb = Rc::clone(&env_slot);

        CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
            Box::new(move |handler| unsafe {
                CreateCoreWebView2EnvironmentWithOptions(
                    PCWSTR::null(),
                    &user_data_wide,
                    None::<&ICoreWebView2EnvironmentOptions>,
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
}

/// Configuration for creating a locked-down `WebViewHost` instance.
#[cfg(windows)]
pub struct WebViewConfig {
    pub parent_hwnd: windows::Win32::Foundation::HWND,
    pub user_data_dir: PathBuf,
    pub initial_url: String,
    pub enable_web_messages: bool,
    pub transparent_background: bool,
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
        use webview2_com::Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_KEY_EVENT_KIND, COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN,
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
            COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL, ICoreWebView2_22,
            ICoreWebView2Controller, ICoreWebView2Settings3,
        };
        use webview2_com::{
            AcceleratorKeyPressedEventHandler, CreateCoreWebView2ControllerCompletedHandler,
            NavigationStartingEventHandler, NewWindowRequestedEventHandler,
            WebMessageReceivedEventHandler, WebResourceRequestedEventHandler, take_pwstr,
        };
        use windows::Win32::Foundation::{LPARAM, RECT, WPARAM};
        use windows::Win32::System::Com::STREAM_SEEK_SET;
        use windows::Win32::UI::Shell::SHCreateMemStream;
        use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, PostMessageW, WM_CLOSE};
        use windows::core::{HSTRING, Interface, PWSTR, w};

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
        let webview = unsafe { controller.CoreWebView2() }?;
        if config.transparent_background {
            apply_transparent_background(&controller, true);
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

                let response =
                    resolve_virtual_request_lazy(&uri, range_header.as_deref(), &registry);

                let body_opt = if response.body.is_empty() {
                    None
                } else {
                    Some(response.body.as_slice())
                };
                let stream = unsafe { SHCreateMemStream(body_opt) };
                if let Some(ref mem_stream) = stream {
                    unsafe {
                        let _ = mem_stream.Seek(0, STREAM_SEEK_SET, None);
                    }
                }
                let reason = HSTRING::from(response.reason);
                let headers = HSTRING::from(response.headers.as_str());
                let web_resp = unsafe {
                    env_for_resources.CreateWebResourceResponse(
                        stream.as_ref(),
                        response.status as i32,
                        &reason,
                        &headers,
                    )?
                };
                unsafe { args.SetResponse(&web_resp)? };
                Ok(())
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
            let msg_handler =
                WebMessageReceivedEventHandler::create(Box::new(move |_sender, args| {
                    let Some(args) = args else {
                        return Ok(());
                    };
                    let mut json_pwstr = PWSTR::null();
                    unsafe { args.WebMessageAsJson(&mut json_pwstr)? };
                    let json = take_pwstr(json_pwstr);
                    if let Ok(decoded) = decode_ui_message(&json) {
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
            controller.SetIsVisible(true)?;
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

    /// Toggles transparent WebView2 composition (`A = 0` vs `A = 255` solid default background).
    pub fn set_transparent_background(&self, transparent: bool) {
        apply_transparent_background(&self.controller, transparent);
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

    /// Requests WebView2 to suspend this hidden renderer (`ICoreWebView2_3::TrySuspend`)
    /// so idle windows consume minimal CPU and working-set RAM.
    pub fn try_suspend(&self) -> Result<()> {
        use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3;
        use webview2_com::TrySuspendCompletedHandler;
        use windows::core::Interface;

        if let Ok(wv3) = self.webview.cast::<ICoreWebView2_3>() {
            let handler = TrySuspendCompletedHandler::create(Box::new(|_res, _successful| Ok(())));
            unsafe {
                let _ = wv3.TrySuspend(&handler);
            }
        }
        Ok(())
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
    fn decode_ui_message_supports_object_and_stringified_json() {
        let obj = r#"{"type":"query_changed","query":"budget"}"#;
        assert_eq!(
            decode_ui_message(obj).unwrap(),
            UiToHost::QueryChanged {
                query: "budget".to_string(),
                scope_stack: Vec::new(),
                mode: None,
            }
        );

        let stringified = serde_json::to_string(obj).unwrap();
        assert_eq!(
            decode_ui_message(&stringified).unwrap(),
            UiToHost::QueryChanged {
                query: "budget".to_string(),
                scope_stack: Vec::new(),
                mode: None,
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
}
