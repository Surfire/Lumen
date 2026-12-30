//! Minimal shared constants, DTOs, and encoding helpers referenced across Windows workspace crates.

use serde::{Deserialize, Serialize};

/// Virtual HTTPS origin serving the embedded Lumen launcher/settings/agent UI bundle.
pub const UI_ORIGIN: &str = "https://lumen-ui.invalid";

/// Virtual HTTPS origin serving sandboxed local preview HTML documents and registered assets.
pub const PREVIEW_ORIGIN: &str = "https://lumen-local.invalid";

/// User-configured custom quicklink (`{query}` or `{argument}` URL template).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomQuicklink {
    pub id: String,
    pub name: String,
    pub keyword: String,
    pub url_template: String,
    #[serde(default)]
    pub pinned: bool,
}

/// Release channel used when checking for Windows updates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    #[default]
    Stable,
    Prerelease,
}

/// Sandboxed preview document descriptor emitted over the UI/host IPC bridge.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewPayload {
    pub path: String,
    pub title: String,
    pub format: String,
    pub token: String,
    pub url: String,
    pub csp_nonce: String,
    pub viewport_height: i32,
    pub match_count: usize,
    #[serde(default)]
    pub sheet_names: Vec<String>,
    #[serde(default)]
    pub active_sheet: usize,
    #[serde(default)]
    pub total_pages: usize,
    #[serde(default)]
    pub current_page: usize,
}

/// Standard RFC 4648 Base64 encoder with `=` padding.
pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}
