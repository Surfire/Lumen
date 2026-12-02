//! Zero-hydration local document preview rendering and virtual origin resource registry.

use crate::protocol::PreviewPayload;
use crate::webview::{PREVIEW_ORIGIN, UI_ORIGIN};
use std::collections::HashMap;
use std::ffi::{CStr, c_char};
use std::path::Path;

unsafe extern "C" {
    fn lumen_preview_xlsx_json(bytes: *const u8, len: usize) -> *mut c_char;
    fn lumen_string_free(string: *mut c_char);
}

/// Outcome of rendering a non-hydrating local document preview.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewOutcome {
    Ready(PreviewPayload),
    Placeholder {
        name: String,
        path: String,
        provider: String,
    },
    Unavailable {
        path: String,
        reason: String,
    },
}

/// In-memory registry serving token-scoped preview HTML/asset bytes over `PREVIEW_ORIGIN`.
#[derive(Clone, Debug, Default)]
pub struct PreviewResourceRegistry {
    entries: HashMap<String, (String, Vec<u8>)>,
}

impl PreviewResourceRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, token: String, mime_type: String, bytes: Vec<u8>) {
        self.entries.insert(token, (mime_type, bytes));
    }

    pub fn get(&self, token: &str) -> Option<(&str, &[u8])> {
        self.entries
            .get(token)
            .map(|(mime, bytes)| (mime.as_str(), bytes.as_slice()))
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

/// Returns `true` only when `url` is strictly inside Lumen's virtual WebView2 origins.
pub fn is_allowed_webview_url(url: &str) -> bool {
    has_origin_prefix(url, UI_ORIGIN) || has_origin_prefix(url, PREVIEW_ORIGIN)
}

fn has_origin_prefix(url: &str, origin: &str) -> bool {
    let Some(rest) = url.strip_prefix(origin) else {
        return false;
    };
    rest.is_empty() || rest.starts_with('/') || rest.starts_with('?') || rest.starts_with('#')
}

/// Renders a non-hydrating preview package for `path`.
pub fn render_preview(
    path: &Path,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
    sheet_index: usize,
) -> PreviewOutcome {
    let _ = (query, registry, sheet_index);
    PreviewOutcome::Unavailable {
        path: path.display().to_string(),
        reason: "Preview renderer not yet implemented".to_string(),
    }
}

/// Decodes an `.xlsx` workbook buffer via `lumen`'s C FFI (`lumen_preview_xlsx_json`).
pub fn preview_xlsx_via_ffi(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    // Keep a Rust reference to `lumen` so every binary/test target links its FFI symbols.
    let _ = lumen::MAX_DOCUMENT;
    let ptr = unsafe { lumen_preview_xlsx_json(bytes.as_ptr(), bytes.len()) };
    if ptr.is_null() {
        return None;
    }
    let json = unsafe { CStr::from_ptr(ptr) }
        .to_str()
        .ok()
        .map(str::to_owned);
    unsafe { lumen_string_free(ptr) };
    json
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

    #[test]
    fn allowed_webview_url_enforces_exact_virtual_origins() {
        assert!(is_allowed_webview_url(UI_ORIGIN));
        assert!(is_allowed_webview_url(&format!("{UI_ORIGIN}/index.html")));
        assert!(is_allowed_webview_url(&format!(
            "{PREVIEW_ORIGIN}/preview/tok?sheet=0"
        )));

        assert!(!is_allowed_webview_url("https://lumen-ui.invalid.evil.com"));
        assert!(!is_allowed_webview_url("https://example.com"));
        assert!(!is_allowed_webview_url("file:///C:/Windows/win.ini"));
        assert!(!is_allowed_webview_url("javascript:alert(1)"));
    }

    #[test]
    fn preview_xlsx_via_ffi_links_and_roundtrips() {
        assert!(preview_xlsx_via_ffi(&[]).is_none());
        assert!(preview_xlsx_via_ffi(b"not-a-zip").is_none());

        let mut cursor = Cursor::new(Vec::new());
        {
            let mut zip = ZipWriter::new(&mut cursor);
            let options =
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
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
                zip.start_file(name, options).unwrap();
                zip.write_all(content.as_bytes()).unwrap();
            }
            zip.finish().unwrap();
        }

        let xlsx_bytes = cursor.into_inner();
        let raw_json = preview_xlsx_via_ffi(&xlsx_bytes).expect("FFI xlsx preview JSON");
        let decoded: serde_json::Value = serde_json::from_str(&raw_json).expect("valid JSON");
        assert_eq!(
            decoded,
            serde_json::json!({
                "sheets": [
                    {
                        "name": "Overview",
                        "rows": [["Revenue", "128"]],
                        "truncated": false
                    }
                ]
            })
        );
    }
}
