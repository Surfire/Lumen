//! Zero-hydration local document preview rendering and virtual origin resource registry.
//!
//! Decomposed into cohesive submodules:
//! - [`registry`]: Token-scoped `PREVIEW_ORIGIN` resource registry, HTML shell & CSS wrapper.
//! - [`cloud`]: Zero-hydration cloud placeholder eligibility, safe resident reads & explicit hydration.
//! - [`render`]: Format renderers delegating Markdown/HTML/XLSX/Delimited to [`lumen_preview`].
//! - [`pdf`]: Lazy continuous PDF rendering & WinRT/WIC native rasterization.
//! - [`formats`]: RTF, SVG, DOCX, PPTX, image header sniffers & search-term highlighters.

mod cloud;
mod formats;
mod pdf;
mod registry;
mod render;
#[cfg(test)]
mod tests;

pub use cloud::{
    ResidentRead, is_path_cloud_placeholder_or_disallowed,
    metadata_is_cloud_placeholder_or_disallowed, read_resident_bounded,
};
pub use cloud::{
    classify_preview_eligibility, hydrate_cloud_placeholder, hydrate_with_driver,
    infer_cloud_provider, is_cloud_filter_reparse_tag, is_disallowed_reparse,
    is_verified_local_directory, is_windows_placeholder_attrs, render_placeholder_html,
    render_placeholder_html_localized, render_preview_with_synthetic_attrs,
};
pub use formats::{extract_rtf_text, parse_image_dimensions, sanitize_svg};
pub use pdf::{render_pdf_page_async, render_pdf_page_from_backing};
pub use registry::{
    PreviewResourceRegistry, compute_image_viewport_height, is_allowed_webview_url,
    parse_pdf_page_subpath, sheet_switch_url,
};

use lumen_win_foundation::shared::PreviewPayload;

/// Index excerpt and PDF matched-page lookup hook decoupled from `lumen-win`'s `EngineHandle`.
pub trait PdfIndexProvider {
    fn excerpt(&self, path: &str, query: Option<&str>, max_chars: usize) -> Option<String>;
    fn pdf_matched_page(&self, path: &str, query: Option<&str>) -> Option<usize>;
}
use cloud::{is_zh_locale, l10n};
use formats::file_display_name;
use pdf::render_pdf_preview;
use render::{
    render_delimited_preview, render_docx_preview_cancellable, render_folder_preview,
    render_html_preview, render_image_preview, render_link_preview, render_markdown_preview,
    render_media_preview, render_pptx_preview, render_rtf_preview, render_svg_preview,
    render_text_preview, render_xlsx_preview, render_zip_preview,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Maximum document byte size for text, Markdown, HTML, and delimited previews (`2 MiB`).
pub const MAX_DOCUMENT_BYTES: usize = lumen::MAX_DOCUMENT as usize;
/// Maximum image byte size (`16 MiB`).
pub const MAX_IMAGE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum Office Open XML archive size (`16 MiB`).
pub const MAX_ARCHIVE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum resident PDF byte size loaded into WinRT in-memory stream (`64 MiB`).
pub const MAX_PDF_BYTES: usize = 64 * 1024 * 1024;
/// Maximum resident PDF byte size streamed directly from disk on Windows (`512 MiB`).
#[cfg_attr(not(windows), allow(dead_code))]
pub const MAX_LARGE_PDF_STREAM_BYTES: usize = 512 * 1024 * 1024;
/// Maximum resident media byte size served for QuickLook `<video>` / `<audio>` previews (`64 MiB`).
pub const MAX_MEDIA_BYTES: usize = 64 * 1024 * 1024;
/// Maximum `.url` / `.webloc` shortcut file byte size (`64 KiB`).
const MAX_LINK_FILE_BYTES: usize = 64 * 1024;
const MAX_FOLDER_PREVIEW_ENTRIES: usize = 40;
const MAX_ZIP_PREVIEW_ENTRIES: usize = 200;
const MAX_PPTX_SLIDES: usize = 200;
const MAX_PPTX_SLIDE_XML: u64 = 2 * 1024 * 1024;
/// Maximum RTF byte size (`16 MiB`).
const MAX_RTF_BYTES: usize = 16 * 1024 * 1024;
/// Maximum SVG byte size (`4 MiB`).
const MAX_SVG_BYTES: usize = 4 * 1024 * 1024;
#[cfg_attr(not(windows), allow(dead_code))]
const MAX_IMAGE_PREVIEW_SIDE: u32 = 1200;
#[cfg_attr(not(windows), allow(dead_code))]
const MAX_ENCODED_IMAGE_BYTES: usize = 2 * 1024 * 1024;
#[cfg_attr(not(windows), allow(dead_code))]
const MAX_PDF_RENDER_DIM: u32 = 1600;
#[cfg_attr(not(windows), allow(dead_code))]
const MAX_RENDERED_PDF_PNG_BYTES: u64 = 16 * 1024 * 1024;
const MAX_PDF_PAGE_CACHE_PAGES: usize = 16;
const MAX_PDF_PAGE_CACHE_BYTES: usize = 24 * 1024 * 1024;
const MAX_RTF_DEPTH: usize = 256;

const MAX_DELIMITED_ROWS: usize = 1500;
const MAX_DELIMITED_COLS: usize = 64;
const MAX_XML_DEPTH: usize = 128;
const MAX_DOCX_ENTRIES: usize = 4096;
const MAX_DOCX_MAIN_XML: u64 = 8 * 1024 * 1024;
const MAX_DOCX_RELS_XML: u64 = 256 * 1024;
const MAX_DOCX_TOTAL_XML: u64 = 16 * 1024 * 1024;
const MAX_DOCX_ATTACHMENTS: usize = 32;
const MAX_DOCX_ATTACHMENT_BYTES: usize = 8 * 1024 * 1024;
const MAX_DOCX_TOTAL_ATTACHMENT_BYTES: usize = 16 * 1024 * 1024;
const MAX_DOCX_PREVIEW_HTML_BYTES: usize = 512 * 1024;
const MAX_HIGHLIGHT_MARKS: usize = 200;
const MAX_REGISTRY_ENTRIES: usize = 256;
// 512 KiB headroom above MAX_MEDIA_BYTES (64 MiB) so a max-size media asset and its HTML wrapper coexist.
const MAX_REGISTRY_BYTES: usize = 64 * 1024 * 1024 + 512 * 1024;

/// Win32 `FILE_ATTRIBUTE_REPARSE_POINT`.
pub const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
/// Win32 `FILE_ATTRIBUTE_OFFLINE`.
pub const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
/// Win32 `FILE_ATTRIBUTE_RECALL_ON_OPEN`.
pub const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
/// Win32 `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`.
pub const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;

/// Win32 `IO_REPARSE_TAG_CLOUD` base tag.
pub const IO_REPARSE_TAG_CLOUD: u32 = 0x9000_001A;
/// Win32 `IO_REPARSE_TAG_CLOUD_MASK`.
pub const IO_REPARSE_TAG_CLOUD_MASK: u32 = 0xFFFF_0FFF;
/// Win32 `IO_REPARSE_TAG_ONEDRIVE`.
pub const IO_REPARSE_TAG_ONEDRIVE: u32 = 0x8000_0021;

const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0000_0010;
#[cfg(target_os = "macos")]
const DARWIN_SF_DATALESS: u32 = 0x4000_0000;

static TOKEN_SEQ: AtomicU64 = AtomicU64::new(1);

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

/// Pre-open eligibility result for zero-hydration preview gating.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewEligibility {
    Resident,
    Placeholder { provider: String },
    Rejected(String),
}

/// Lifecycle outcome emitted by explicit user-triggered cloud placeholder hydration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HydrationEvent {
    Progress(Option<u8>),
    Completed,
    Cancelled,
    Failed(String),
}

/// Source backing for lazy per-page PDF rendering in the active preview session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PdfSourceBacking {
    Bytes(std::sync::Arc<Vec<u8>>),
    ResidentFile(PathBuf),
}

/// Lookup result for a lazy-rendered PDF page request (`PREVIEW_ORIGIN/pdf-page/<token>/<page>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PdfPageLookup {
    Hit(Vec<u8>),
    Miss(PdfSourceBacking),
    NotFound,
}

/// support (e.g. `.mp4`, `.zip`, `.iso`), checked passively without opening or hydrating the file.
pub fn unsupported_preview_reason(path: &Path) -> Option<String> {
    unsupported_preview_reason_localized(path, "en-US")
}

/// Localized variant of [`unsupported_preview_reason`].
pub fn unsupported_preview_reason_localized(path: &Path, locale: &str) -> Option<String> {
    let is_zh = is_zh_locale(locale);
    if fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        return None;
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if ext.is_empty() {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if is_supported_extensionless_text_name(&name) {
            return None;
        }
        return Some(
            l10n(
                is_zh,
                "暂不支持预览此文件类型",
                "Preview is not supported for this file type",
            )
            .to_string(),
        );
    }
    if is_supported_preview_extension(&ext) {
        return None;
    }
    Some(if is_zh {
        format!("暂不支持预览 .{ext} 文件")
    } else {
        format!("Preview is not supported for .{ext} files")
    })
}

/// Returns `Some(reason)` when `path` is not supported even by the expanded QuickLook renderer
/// (checked passively without opening or hydrating cloud files).
pub fn unsupported_quicklook_preview_reason_localized(path: &Path, locale: &str) -> Option<String> {
    let is_zh = is_zh_locale(locale);
    if fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        return None;
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if ext.is_empty() {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if is_supported_extensionless_text_name(&name) {
            return None;
        }
        return Some(
            l10n(
                is_zh,
                "暂不支持预览此文件类型",
                "Preview is not supported for this file type",
            )
            .to_string(),
        );
    }
    if is_supported_preview_extension(&ext) || is_quicklook_extra_extension(&ext) {
        return None;
    }
    Some(if is_zh {
        format!("暂不支持预览 .{ext} 文件")
    } else {
        format!("Preview is not supported for .{ext} files")
    })
}

fn is_quicklook_extra_extension(ext: &str) -> bool {
    matches!(
        ext,
        "pptx"
            | "url"
            | "webloc"
            | "zip"
            | "mp4"
            | "m4v"
            | "mov"
            | "webm"
            | "mkv"
            | "mp3"
            | "wav"
            | "m4a"
            | "ogg"
            | "flac"
    )
}

fn is_supported_extensionless_text_name(lower_name: &str) -> bool {
    matches!(
        lower_name,
        "readme"
            | "license"
            | "licence"
            | "changelog"
            | "authors"
            | "contributors"
            | "notice"
            | "makefile"
            | "dockerfile"
            | "procfile"
            | "rakefile"
            | "gemfile"
            | "vagrantfile"
            | "justfile"
            | ".gitignore"
            | ".gitattributes"
            | ".gitmodules"
            | ".editorconfig"
            | ".dockerignore"
            | ".env"
    )
}

fn is_supported_preview_extension(ext: &str) -> bool {
    matches!(
        ext,
        "md" | "markdown"
            | "mdx"
            | "html"
            | "htm"
            | "docx"
            | "xlsx"
            | "csv"
            | "tsv"
            | "pdf"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "bmp"
            | "ico"
            | "heic"
            | "heif"
            | "rtf"
            | "txt"
            | "text"
            | "rst"
            | "tex"
            | "bib"
            | "org"
            | "adoc"
            | "asciidoc"
            | "srt"
            | "vtt"
            | "svg"
            | "env"
            | "gitignore"
            | "gitattributes"
            | "dockerignore"
            | "editorconfig"
            | "lock"
            | "jsonl"
            | "ndjson"
            | "properties"
            | "kdl"
            | "ron"
            | "nix"
            | "tf"
            | "tfvars"
            | "hcl"
            | "scala"
            | "clj"
            | "cljs"
            | "groovy"
            | "pl"
            | "pm"
            | "jl"
            | "nim"
            | "asm"
            | "s"
            | "diff"
            | "patch"
    ) || is_code_extension(ext)
}

/// Renders a non-hydrating preview package for `path`.
pub fn render_preview(
    path: &Path,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
    sheet_index: usize,
) -> PreviewOutcome {
    render_preview_with_provider(path, query, registry, sheet_index, None)
}

/// Renders a non-hydrating preview package for `path`, reusing `engine` for indexed PDF excerpts
/// when available so preview never spawns a `lumen-names` background thread.
pub fn render_preview_with_provider(
    path: &Path,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
    sheet_index: usize,
    engine: Option<&dyn PdfIndexProvider>,
) -> PreviewOutcome {
    render_preview_with_options_provider(path, query, registry, sheet_index, 0, "zh-CN", engine)
}

/// Renders a localized, non-hydrating preview package for `path`, supporting explicit PDF `page`
/// selection (`1`-based, or `0` to auto-select matched page / page 1) and `locale`.
pub fn render_preview_with_options_provider(
    path: &Path,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
    sheet_index: usize,
    page: usize,
    locale: &str,
    engine: Option<&dyn PdfIndexProvider>,
) -> PreviewOutcome {
    render_preview_with_options_cancellable(
        path,
        query,
        registry,
        sheet_index,
        page,
        locale,
        engine,
        None,
    )
    .unwrap_or_else(|| PreviewOutcome::Unavailable {
        path: path.display().to_string(),
        reason: String::new(),
    })
}

#[allow(clippy::too_many_arguments)]
fn render_preview_with_options_cancellable(
    path: &Path,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
    sheet_index: usize,
    page: usize,
    locale: &str,
    engine: Option<&dyn PdfIndexProvider>,
    cancel: Option<(&AtomicU64, u64)>,
) -> Option<PreviewOutcome> {
    if is_render_cancelled(cancel) {
        return None;
    }
    let path_str = path.display().to_string();
    let title = file_display_name(path);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let format = PreviewFormat::from_extension(&ext);
    let outcome = match format {
        PreviewFormat::Pdf => render_pdf_preview(
            path, &title, &path_str, query, registry, page, locale, engine,
        ),
        PreviewFormat::Image => {
            render_image_preview(path, &title, &path_str, &ext, locale, registry)
        }
        PreviewFormat::Svg => render_svg_preview(path, &title, &path_str, locale, registry),
        PreviewFormat::Rtf => render_rtf_preview(path, &title, &path_str, query, locale, registry),
        PreviewFormat::Docx => {
            return render_docx_preview_cancellable(
                path, &title, &path_str, query, locale, registry, cancel,
            );
        }
        PreviewFormat::Xlsx => render_xlsx_preview(
            path,
            &title,
            &path_str,
            query,
            registry,
            sheet_index,
            locale,
        ),
        PreviewFormat::Delimited => {
            let delimiter = if ext == "tsv" { '\t' } else { ',' };
            render_delimited_preview(
                path, &title, &path_str, &ext, delimiter, query, locale, registry,
            )
        }
        PreviewFormat::Markdown => {
            render_markdown_preview(path, &title, &path_str, query, locale, registry)
        }
        PreviewFormat::Html => {
            render_html_preview(path, &title, &path_str, query, locale, registry)
        }
        PreviewFormat::CodeOrText { is_code } => render_text_preview(
            path, &title, &path_str, &ext, is_code, query, locale, registry,
        ),
    };
    if is_render_cancelled(cancel) {
        return None;
    }
    Some(outcome)
}

#[inline]
fn is_render_cancelled(cancel: Option<(&AtomicU64, u64)>) -> bool {
    cancel.is_some_and(|(gen_atom, expected)| gen_atom.load(Ordering::Acquire) != expected)
}

/// Renders a localized, non-hydrating QuickLook preview package for `path`, supporting folders,
/// `.zip`, `.pptx`, `.url`/`.webloc`, audio/video media, and all standard document/code formats.
pub fn render_quicklook_preview_with_options_provider(
    path: &Path,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
    sheet_index: usize,
    page: usize,
    locale: &str,
    engine: Option<&dyn PdfIndexProvider>,
) -> PreviewOutcome {
    render_quicklook_preview_with_options_cancellable_provider(
        path,
        query,
        registry,
        sheet_index,
        page,
        locale,
        engine,
        None,
    )
    .unwrap_or_else(|| PreviewOutcome::Unavailable {
        path: path.display().to_string(),
        reason: String::new(),
    })
}

/// Cancellable variant of [`render_quicklook_preview_with_options_provider`]; returns `None` immediately
/// when `cancel` indicates a newer preview generation has superseded this render.
#[allow(clippy::too_many_arguments)]
pub fn render_quicklook_preview_with_options_cancellable_provider(
    path: &Path,
    query: Option<&str>,
    registry: &mut PreviewResourceRegistry,
    sheet_index: usize,
    page: usize,
    locale: &str,
    engine: Option<&dyn PdfIndexProvider>,
    cancel: Option<(&AtomicU64, u64)>,
) -> Option<PreviewOutcome> {
    if is_render_cancelled(cancel) {
        return None;
    }
    let path_str = path.display().to_string();
    let title = file_display_name(path);
    if fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) {
        return Some(render_folder_preview(
            path, &title, &path_str, query, locale, registry,
        ));
    }
    if let Some(reason) = unsupported_quicklook_preview_reason_localized(path, locale) {
        return Some(PreviewOutcome::Unavailable {
            path: path_str,
            reason,
        });
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let outcome = match ext.as_str() {
        "pptx" => render_pptx_preview(path, &title, &path_str, query, locale, registry),
        "url" | "webloc" => {
            render_link_preview(path, &title, &path_str, &ext, query, locale, registry)
        }
        "zip" => render_zip_preview(path, &title, &path_str, query, locale, registry),
        "mp4" | "m4v" | "mov" | "webm" | "mkv" | "mp3" | "wav" | "m4a" | "ogg" | "flac" => {
            render_media_preview(path, &title, &path_str, &ext, locale, registry)
        }
        _ => {
            return render_preview_with_options_cancellable(
                path,
                query,
                registry,
                sheet_index,
                page,
                locale,
                engine,
                cancel,
            );
        }
    };
    if is_render_cancelled(cancel) {
        return None;
    }
    Some(outcome)
}

/// Decodes an `.xlsx` workbook buffer into preview JSON directly via [`lumen_preview::office`]
/// in safe Rust (replacing the legacy Rust-to-Rust C FFI round-trip).
pub fn preview_xlsx_via_ffi(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    lumen_preview::extract_xlsx_preview_json(bytes).ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PreviewFormat {
    Markdown,
    Html,
    Docx,
    Xlsx,
    Delimited,
    Pdf,
    Image,
    Svg,
    Rtf,
    CodeOrText { is_code: bool },
}

impl PreviewFormat {
    fn from_extension(ext: &str) -> Self {
        match ext {
            "md" | "markdown" | "mdx" => Self::Markdown,
            "html" | "htm" => Self::Html,
            "docx" => Self::Docx,
            "xlsx" => Self::Xlsx,
            "csv" | "tsv" => Self::Delimited,
            "pdf" => Self::Pdf,
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "heic" | "heif" => {
                Self::Image
            }
            "svg" => Self::Svg,
            "rtf" => Self::Rtf,
            _ if is_code_extension(ext) => Self::CodeOrText { is_code: true },
            _ => Self::CodeOrText { is_code: false },
        }
    }
}

fn is_code_extension(ext: &str) -> bool {
    matches!(
        ext,
        "rs" | "swift"
            | "py"
            | "js"
            | "jsx"
            | "ts"
            | "tsx"
            | "mjs"
            | "cjs"
            | "c"
            | "h"
            | "cc"
            | "cpp"
            | "cxx"
            | "hpp"
            | "go"
            | "java"
            | "kt"
            | "kts"
            | "cs"
            | "rb"
            | "php"
            | "sh"
            | "bash"
            | "zsh"
            | "ps1"
            | "bat"
            | "cmd"
            | "sql"
            | "css"
            | "scss"
            | "less"
            | "vue"
            | "svelte"
            | "toml"
            | "ini"
            | "cfg"
            | "conf"
            | "yaml"
            | "yml"
            | "json"
            | "jsonc"
            | "xml"
            | "plist"
            | "gradle"
            | "cmake"
            | "r"
            | "lua"
            | "dart"
            | "zig"
            | "ex"
            | "exs"
            | "elm"
            | "hs"
            | "ml"
            | "proto"
            | "graphql"
            | "log"
    )
}
