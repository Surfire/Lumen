//! Single-source-of-truth Document Preview & Markdown Core for Lumen.
//!
//! Upholds formal invariants:
//! - `INV-78`: Quote/comment/RCDATA-aware strict offline CSP `<meta>` injection & `refresh` stripping.
//! - `INV-79`: Linear $O(N)$ Markdown inline parsing & `HTMLSanitizer` up to 2 MiB / 4 MiB.
//! - `INV-80`: Odd-only trailing backslash hard break in Markdown paragraphs.

pub mod delimited;
pub mod html_sanitizer;
pub mod markdown;
pub mod office;

pub use delimited::{
    DEFAULT_MAX_DELIMITED_COLS, DEFAULT_MAX_DELIMITED_ROWS, DelimitedTable, excel_column_name,
    is_numeric_cell, parse_delimited, render_delimited_html,
};
pub use html_sanitizer::{
    DEFAULT_OFFLINE_CSP, HTMLSanitizer, MAX_HTML_BYTES, ResolvedImageSource, escape_html,
    first_uncommented_tag_range, inject_head_snippet, inject_strict_offline_csp,
    strip_blocked_meta_tags,
};
pub use markdown::{
    MAX_MARKDOWN_BYTES, MarkdownBlock, MarkdownDocument, MarkdownInline, MarkdownListItem,
    MarkdownParser, StreamingMarkdownSplit, SyntaxToken, SyntaxTokenKind, TableAlign,
    split_streaming_markdown, tokenize_code,
};
pub use office::{
    DocxBlock, DocxPreview, XlsxPreviewModel, XlsxPreviewSheet, extract_docx_preview,
    extract_docx_preview_from_reader, extract_xlsx_preview_json, extract_xlsx_preview_model,
    extract_xlsx_preview_model_from_reader,
};
